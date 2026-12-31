//! What plugins can do, as calls with plain values, so that hosts for any
//! language can offer it. Names and meaning follow the API of Sublime Text:
//! positions count characters, regions are `[a, b]`, views and windows are
//! numbers.

use crate::app::{App, Effect, FileDialog, Popup};
use crate::files::{OpenFlags, parse_position};
use crate::find::{FindFlags, Finder};
use crate::motion;
use crate::phantom::{Navigate, Phantom, Place};
use crate::quick::{self, Item};
use crate::region::Region;
use crate::symbols::Kind;
use crate::view::{RegionSet, ViewId};
use crate::window::{Layout, WindowId};
use remex_config::{Map, Settings, Value, json, map};
use remex_syntax::{ScopeStack, Selector, scope_names, scope_string};
use remex_text::{Encoding, LineEnding, Places, Rope};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// Functions of a plugin that are called later, known by number.
pub trait Callbacks {
    fn call(&self, app: &mut App, id: i64, args: Vec<Value>);
}

type Res = Result<Value, String>;

struct Args<'a>(&'a [Value]);

impl Args<'_> {
    fn get(&self, i: usize) -> &Value {
        self.0.get(i).unwrap_or(&Value::Null)
    }
    fn str(&self, i: usize) -> Result<&str, String> {
        self.get(i).as_str().ok_or_else(|| format!("argument {} must be a string", i + 1))
    }
    fn text(&self, i: usize) -> &str {
        self.get(i).as_str().unwrap_or("")
    }
    fn int(&self, i: usize, default: i64) -> i64 {
        self.get(i).as_i64().unwrap_or(default)
    }
    fn index(&self, i: usize) -> usize {
        self.int(i, 0).max(0) as usize
    }
    fn bool(&self, i: usize, default: bool) -> bool {
        match self.get(i) {
            Value::Null => default,
            v => v.truthy(),
        }
    }
    /// A callback, if one was given.
    fn callback(&self, i: usize) -> Option<i64> {
        self.get(i).as_i64()
    }
}

/// Byte offset of a character.
fn byte(places: &Places, at: i64) -> usize {
    places.byte(at.max(0) as usize)
}

fn region(places: &Places, v: &Value) -> Result<Region, String> {
    match v {
        Value::Array(r) if r.len() >= 2 => {
            let at =
                |i: usize| r[i].as_f64().map(|n| byte(places, n as i64)).ok_or("a region has two numbers");
            Ok(Region::new(at(0)?, at(1)?))
        }
        v => {
            let at = v.as_f64().ok_or("a position or region is missing")?;
            Ok(Region::caret(byte(places, at as i64)))
        }
    }
}

/// The scopes at a position that a plugin gave. After the end of the text there
/// is only that of the syntax; right at the end those before it count.
fn scopes(app: &mut App, v: ViewId, asked: &Args, at: usize) -> ScopeStack {
    let b = app.buffer_mut(v);
    let past = asked.get(0).as_f64().is_some_and(|n| n > b.rope.char_len() as f64);
    if past { b.highlighter.root_scope() } else { b.scope_at(at) }
}

/// How far the ends of a region lie outside the text.
fn over(rope: &Rope, asked: &Value) -> (i64, i64) {
    let n = rope.char_len() as i64;
    let over = |i: usize| {
        let at = asked.items().get(i).and_then(Value::as_f64).unwrap_or(0.0) as i64;
        at - at.clamp(0, n)
    };
    (over(0), over(1))
}

/// Moves the ends of a range as far as the ends of what was asked for lie
/// outside the text. Loops of plugins that go line by line end by that.
fn outside(rope: &Rope, asked: &Value, r: Range<usize>) -> Value {
    let n = rope.char_len() as i64;
    let over = |v: Option<&Value>| {
        let at = v.and_then(Value::as_f64).unwrap_or(0.0) as i64;
        (at, at - at.clamp(0, n))
    };
    let (a, b) = match asked {
        Value::Array(r) => (over(r.first()), over(r.get(1))),
        v => (over(Some(v)), over(Some(v))),
    };
    let chars = |at: usize| rope.byte_to_char(at) as i64;
    vec![(chars(r.start) + a.min(b).1).into(), (chars(r.end) + a.max(b).1).into()].into()
}

fn regions(places: &Places, v: &Value) -> Result<Vec<Region>, String> {
    v.items().iter().map(|r| region(places, r)).collect()
}

fn from_region(places: &Places, r: &Region) -> Value {
    from_range(places, &(r.a..r.b))
}

fn from_range(places: &Places, r: &Range<usize>) -> Value {
    vec![places.char(r.start).into(), places.char(r.end).into()].into()
}

fn list<T>(items: impl IntoIterator<Item = T>, f: impl FnMut(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(f).collect())
}

fn strings<S: Into<String>>(items: impl IntoIterator<Item = S>) -> Value {
    list(items, |s| Value::Str(s.into()))
}

fn path_value(p: &Path) -> Value {
    p.to_string_lossy().as_ref().into()
}

fn id_of_view(v: Option<ViewId>) -> Value {
    v.map(|v| v.0 as i64).into()
}

fn id_of_window(w: Option<WindowId>) -> Value {
    w.map(|w| w.0 as i64).into()
}

/// Runs a function of the API. Arguments come in the order of Sublime Text;
/// for functions of views and windows their number comes first.
pub fn call(app: &mut App, back: &Rc<dyn Callbacks>, name: &str, args: &[Value]) -> Res {
    let Some((class, method)) = name.split_once('.') else {
        return Err(format!("there is no function {name}"));
    };
    let first = || args.first().and_then(Value::as_i64).unwrap_or(-1).max(0) as u64;
    let rest = Args(args.get(1..).unwrap_or_default());
    match class {
        "app" => app_call(app, back, method, &Args(args)),
        "settings" => settings_call(app, method, &Args(args)),
        "window" => {
            let w = WindowId(first());
            match (app.window(w).is_some(), method) {
                (known, "is_valid") => Ok(known.into()),
                (true, _) => window_call(app, back, w, method, &rest),
                (false, _) => Ok(Value::Null),
            }
        }
        "view" => {
            let v = ViewId(first());
            match (app.views.contains_key(&v), method) {
                (known, "is_valid") => Ok(known.into()),
                (true, _) => view_call(app, back, v, method, &rest),
                (false, _) => Ok(Value::Null),
            }
        }
        _ => Err(format!("there is no function {name}")),
    }
    .map_err(|e| format!("{name}: {e}"))
}

fn later(back: &Rc<dyn Callbacks>, id: i64) -> impl Fn(&mut App, Vec<Value>) + 'static + use<> {
    let back = back.clone();
    move |app, args| back.call(app, id, args)
}

fn app_call(app: &mut App, back: &Rc<dyn Callbacks>, method: &str, a: &Args) -> Res {
    Ok(match method {
        "version" => env!("CARGO_PKG_VERSION").into(),
        "platform" => match std::env::consts::OS {
            "macos" => "osx",
            "windows" => "windows",
            _ => "linux",
        }
        .into(),
        "arch" => if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" }.into(),
        "packages_path" => path_value(&app.prefs.paths.packages()),
        "installed_packages_path" => path_value(&app.prefs.paths.installed()),
        "local_path" => path_value(&app.prefs.paths.local()),
        "cache_path" => path_value(&app.prefs.paths.local().join("Cache")),
        "auto_setting" => auto_setting(app, &app.prefs.global(), a.str(0)?),
        "trash" => {
            app.effects.push(crate::Effect::Trash(a.str(0)?.into()));
            Value::Null
        }
        // An empty file. Returns what is wrong, if anything.
        "create_file" => {
            let path = Path::new(a.str(0)?);
            let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
            match made.and_then(|()| std::fs::File::create_new(path)) {
                Ok(_) => Value::Null,
                Err(e) => format!("{}: {e}", path.display()).as_str().into(),
            }
        }
        // Views of the file follow it. Returns what is wrong, if anything.
        "move_file" => {
            let (old, new) = (Path::new(a.str(0)?), Path::new(a.str(1)?));
            if new.symlink_metadata().is_ok() {
                return Ok(format!("{} exists already", new.display()).as_str().into());
            }
            let made = new.parent().map_or(Ok(()), std::fs::create_dir_all);
            match made.and_then(|()| std::fs::rename(old, new)) {
                Ok(()) => {
                    app.follow_file(old, new);
                    Value::Null
                }
                Err(e) => format!("{}: {e}", old.display()).as_str().into(),
            }
        }
        "executable_path" => std::env::current_exe().map_or(Value::Null, |p| path_value(&p)),
        "active_window" => id_of_window(app.active_window),
        "windows" => list(&app.windows, |w| (w.id.0 as i64).into()),
        "new_window" => id_of_window(Some(app.new_window())),
        "run_command" => {
            let name = a.str(0)?.to_owned();
            app.run_quietly(None, None, &name, a.get(1)).into()
        }
        "log" => {
            app.log(a.text(0));
            Value::Null
        }
        "want_changes" => {
            app.plugins.wants_changes = true;
            Value::Null
        }
        "want_files" => {
            app.plugins.wants_files = true;
            Value::Null
        }
        // The number of a rename, which waits from now on.
        "hold_rename" => app.hold_rename(a.int(0, 0) as u64).into(),
        // Does it. Returns what is wrong, if anything.
        "finish_rename" => match app.finish_rename(a.int(0, 0) as u64) {
            Ok(()) => Value::Null,
            Err(e) => e.as_str().into(),
        },
        // The number of a save, which waits from now on, but not longer than this.
        "hold_save" => {
            let v = ViewId(a.int(0, 0) as u64);
            let limit = Duration::from_millis(a.int(1, 1000).clamp(0, 60_000) as u64);
            if !app.views.contains_key(&v) {
                return Ok(Value::Null);
            }
            app.hold_save(v, limit).map(|n| n as i64).into()
        }
        "is_save_held" => app.is_save_held(a.int(0, 0) as u64).into(),
        "finish_save" => {
            app.finish_save(a.int(0, 0) as u64);
            Value::Null
        }
        // What an item of the list of completions inserts, and HTML about it.
        "describe_completion" => {
            crate::complete::describe(app, a.str(0)?, a.text(1));
            Value::Null
        }
        // The number of the question, a list or nothing, and options.
        "add_completions" => {
            let (o, items) = (a.get(2), a.get(1));
            let off = |k: &str| o.bool(k) == Some(false);
            let on = |k: &str| o.bool(k) == Some(true);
            let wishes = crate::complete::Wishes {
                no_words: off("words"),
                no_files: off("files"),
                dynamic: on("dynamic"),
                ordered: on("ordered"),
            };
            let items = (!items.is_null())
                .then(|| items.items().iter().filter_map(crate::complete::from_value).collect());
            crate::complete::add(app, a.int(0, 0) as u64, items, wishes);
            Value::Null
        }
        "status_message" => {
            app.status(None, a.text(0));
            Value::Null
        }
        "get_clipboard" => app.platform.clipboard().unwrap_or_default().into(),
        "set_clipboard" => {
            app.platform.set_clipboard(a.text(0));
            Value::Null
        }
        "open_url" => {
            app.effects.push(Effect::OpenUrl(a.str(0)?.to_owned()));
            Value::Null
        }
        // Text, buttons, and what gets the index of the button.
        "ask" => {
            let buttons: Vec<String> = a.get(1).items().iter().filter_map(Value::to_text).collect();
            let buttons = if buttons.is_empty() { vec!["OK".to_owned()] } else { buttons };
            let done = a.callback(2).map(|id| later(back, id));
            app.effects.push(Effect::Ask(
                a.text(0).to_owned(),
                buttons,
                Box::new(move |app, i| {
                    if let Some(f) = done {
                        f(app, vec![i.into()]);
                    }
                }),
            ));
            Value::Null
        }
        // Options and what gets the list of paths.
        "file_dialog" => {
            let o = a.get(0);
            let directory = o.str("directory").map(PathBuf::from);
            let flag = |k: &str| o.bool(k).unwrap_or(false);
            let dialog = if flag("save") {
                FileDialog::Save { directory, name: o.str("name").unwrap_or("").to_owned() }
            } else {
                let folders = flag("folders");
                FileDialog::Open { folders, files: !folders, multiple: flag("multiple"), directory }
            };
            let done = later(back, a.callback(1).ok_or("a function is missing")?);
            let w = app.active_window.ok_or("there is no window")?;
            let done =
                move |app: &mut App, paths: Vec<PathBuf>| done(app, vec![list(&paths, |p| path_value(p))]);
            app.effects.push(Effect::Dialog(w, dialog, Box::new(done)));
            Value::Null
        }
        // A name, a size, and what gets the settings of a font or nothing.
        "choose_font" => {
            let done = later(back, a.callback(2).ok_or("a function is missing")?);
            let done = move |app: &mut App, font: Option<(String, f64)>| {
                let chosen =
                    font.map(|(name, size)| Value::from(map! { "font_face" => name, "font_size" => size }));
                done(app, vec![chosen.into()]);
            };
            app.effects.push(Effect::ChooseFont(a.text(0).to_owned(), a.get(1).as_f64(), Rc::new(done)));
            Value::Null
        }
        "set_timeout" => {
            let done = later(back, a.callback(0).ok_or("a function is missing")?);
            let delay = Duration::from_millis(a.index(1) as u64);
            app.after(delay, move |app| done(app, vec![]));
            Value::Null
        }
        "find_program" => {
            crate::environment::load(app);
            let outside: Vec<_> = a.get(1).items().iter().filter_map(Value::as_str).map(Into::into).collect();
            crate::environment::find_program(a.str(0)?, &outside).as_deref().map(path_value).into()
        }
        "score_selector" => score(ScopeStack::parse(a.str(0)?), a.str(1)?),
        "find_resources" => {
            let pattern = a.str(0)?.to_lowercase();
            let name =
                |f: &str| crate::sidebar::glob(&pattern, &f.rsplit('/').next().unwrap_or(f).to_lowercase());
            // No pattern at all means every file.
            strings(app.prefs.packages.find(|f| pattern.is_empty() || name(f)))
        }
        "load_resource" => {
            let path = a.str(0)?;
            app.prefs.packages.read_text(path).ok_or_else(|| format!("{path} was not found"))?.into()
        }
        // Each byte as a character with that number.
        "load_binary_resource" => {
            let path = a.str(0)?;
            let bytes = app.prefs.packages.read(path).ok_or_else(|| format!("{path} was not found"))?;
            bytes.into_iter().map(char::from).collect::<String>().into()
        }
        "recent_files" => list(&app.recent_files, |p| path_value(p)),
        "recent_folders" => list(&app.recent_folders, |p| path_value(p)),
        "recent_projects" => list(&app.recent_projects, |p| path_value(p)),
        "packages" => strings(app.prefs.packages.names()),
        "package_files" => strings(app.prefs.packages.package_files(a.str(0)?)),
        "encode_value" => match a.bool(1, false) {
            true => json::to_string_pretty(a.get(0)),
            false => json::to_string(a.get(0)),
        }
        .into(),
        "decode_value" => json::parse(a.str(0)?).map_err(|e| e.to_string())?,
        "list_syntaxes" => list(app.prefs.syntaxes.syntaxes(), syntax_value),
        "find_syntax_for_file" => {
            let name = Path::new(a.str(0)?).file_name().map(|n| n.to_string_lossy().into_owned());
            let set = &app.prefs.syntaxes;
            let found = set.detect(name.as_deref(), a.text(1));
            found.or_else(|| set.by_scope("text.plain")).map(syntax_value).into()
        }
        "expand_variables" => {
            let vars: Vec<(String, String)> = (a.get(1).as_object().iter().flat_map(|m| m.iter()))
                .map(|(k, v)| (k.to_owned(), v.to_text().unwrap_or_default()))
                .collect();
            crate::exec::expand_vars(a.get(0), &vars)
        }
        "ui_info" => {
            let settings = app.prefs.global();
            let scheme = app.prefs.scheme(&settings);
            let named = scheme.palette().into_iter();
            let colors: Map = named.map(|(name, c)| (name.to_owned(), Value::from(hex(c)))).collect();
            map! {
                "dark" => app.prefs.dark,
                "color_scheme" => app.prefs.resolve_auto(&settings, "color_scheme"),
                "theme" => app.prefs.resolve_auto(&settings, "theme"),
                "background" => hex(scheme.background()),
                "foreground" => hex(scheme.foreground()),
                "colors" => colors,
            }
            .into()
        }
        "macro" => {
            let step = |(name, args): &(String, Value)| {
                map! { "command" => name.as_str(), "args" => args.clone() }.into()
            };
            list(&app.macros.steps, step)
        }
        "plugin_status" => {
            app.plugins.status = a.get(0).as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            app.redraw = true;
            Value::Null
        }
        _ => return Err("there is no such function".into()),
    })
}

fn hex(c: remex_theme::Color) -> String {
    let n = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    let alpha = if n(c.a) < 255 { format!("{:02x}", n(c.a)) } else { String::new() };
    format!("#{:02x}{:02x}{:02x}{alpha}", n(c.r), n(c.g), n(c.b))
}

fn syntax_value(s: &remex_syntax::SyntaxInfo) -> Value {
    map! {
        "path" => s.path.as_str(), "name" => s.name.as_str(), "scope" => s.scope.as_str(), "hidden" => s.hidden
    }
    .into()
}

/// Whether searches that begin outside of the text stop at its end.
fn is_class(app: &App, v: ViewId, rope: &Rope, at: usize, classes: i64, separators: &str) -> bool {
    motion::classify(rope, at, separators, &app.view(v).options.sub_separators) & classes != 0
}

/// Matching nothing counts as 0, and the least match as 1.
fn score(scopes: ScopeStack, selector: &str) -> Value {
    let score = Selector::new(selector).score(scopes);
    Value::Int(score.map_or(0, |s| (s as i64).max(1)))
}

/// Settings of files such as `Preferences.sublime-settings`.
fn settings_call(app: &mut App, method: &str, a: &Args) -> Res {
    let name = a.str(0)?.to_owned();
    Ok(match method {
        "load" => Value::Object((*app.prefs.settings_file(&name)).clone()),
        "get" => app.prefs.settings_file(&name).get(a.str(1)?).cloned().unwrap_or_else(|| a.get(2).clone()),
        "default" => app.prefs.default_of(&name, a.str(1)?).into(),
        // Without a value it is erased.
        "set" => {
            app.set_in_file(&name, a.str(1)?, Some(a.get(2).clone()).filter(|v| !v.is_null()));
            Value::Null
        }
        // Name and changes, where null removes a key.
        "save" => {
            let path = app.prefs.paths.user().join(&name);
            let mut text = std::fs::read_to_string(&path).unwrap_or_else(|_| "{\n}\n".into());
            for (k, v) in a.get(1).as_object().iter().flat_map(|m| m.iter()) {
                let v = Some(v).filter(|v| !v.is_null());
                text = json::set_key(&text, k, v).map_err(|e| format!("{name}: {e}"))?;
                app.prefs.set_unsaved(&name, k, None, true);
            }
            std::fs::create_dir_all(app.prefs.paths.user()).map_err(|e| e.to_string())?;
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            app.file_written(&path);
            Value::Null
        }
        _ => return Err("there is no such function".into()),
    })
}

/// The number of a tab, and whether it is a document instead of text.
fn sheet(app: &App, v: Option<ViewId>) -> Value {
    v.map(|v| Value::from(vec![(v.0 as i64).into(), app.is_page(v).into()])).into()
}

fn window_call(app: &mut App, back: &Rc<dyn Callbacks>, w: WindowId, method: &str, a: &Args) -> Res {
    let win = app.window(w).expect("checked by the caller");
    Ok(match method {
        "active_view" => id_of_view(win.active_view().filter(|v| !app.is_page(*v))),
        "blank_view" => id_of_view(app.blank_view(w)),
        "focused_view" => id_of_view(win.focused_view()),
        // Views and sheets without the previews, if asked for.
        "views" | "sheets" => {
            let preview = |v: &ViewId| win.groups.iter().any(|g| g.transient == Some(*v));
            let all = win.tabs().filter(|v| a.bool(0, true) || !preview(v));
            match method {
                "views" => list(all.filter(|v| !app.is_page(*v)), |v| (v.0 as i64).into()),
                _ => list(all, |v| sheet(app, Some(v))),
            }
        }
        "active_sheet" => sheet(app, win.active_view()),
        "active_sheet_in_group" => sheet(app, win.groups.get(a.index(0)).and_then(|g| g.active)),
        "transient_sheet_in_group" => sheet(app, win.groups.get(a.index(0)).and_then(|g| g.transient)),
        "sheets_in_group" => {
            list(win.groups.get(a.index(0)).map_or(&[][..], |g| &g.tabs), |v| sheet(app, Some(*v)))
        }
        // Name, contents, whether it is a preview, the group, and what gets
        // links and the end.
        "new_html_sheet" => {
            if let Some(g) = usize::try_from(a.int(3, -1)).ok().filter(|g| *g < win.groups.len()) {
                app.window_mut(w).expect("known").active_group = g;
            }
            let v = app.new_page(w, a.text(0), a.text(1), a.bool(2, false));
            let page = app.view_mut(v).page.as_mut().expect("is one");
            page.on_navigate = a.callback(4).map(|id| {
                let f = later(back, id);
                Rc::new(move |app: &mut App, href: &str| f(app, vec![href.into()])) as _
            });
            page.on_close = a.callback(5).map(|id| {
                let f = later(back, id);
                Rc::new(move |app: &mut App| f(app, vec![])) as _
            });
            sheet(app, Some(v))
        }
        "num_groups" => win.groups.len().into(),
        "active_group" => win.active_group.into(),
        "views_in_group" => {
            let tabs = win.groups.get(a.index(0)).map_or(&[][..], |g| &g.tabs);
            list(tabs.iter().filter(|v| !app.is_page(**v)), |v| (v.0 as i64).into())
        }
        "active_view_in_group" => {
            let v = win.groups.get(a.index(0)).and_then(|g| g.active);
            id_of_view(v.filter(|v| !app.is_page(*v)))
        }
        "transient_view_in_group" => {
            let v = win.groups.get(a.index(0)).and_then(|g| g.transient);
            id_of_view(v.filter(|v| !app.is_page(*v)))
        }
        "focus_group" => {
            if let Some(v) = win.groups.get(a.index(0)).map(|g| g.active) {
                match v {
                    Some(v) => app.activate(w, v),
                    None => app.window_mut(w).expect("known").active_group = a.index(0),
                }
            }
            Value::Null
        }
        "focus_view" => {
            let v = ViewId(a.index(0) as u64);
            // The output or the input of the panel that is shown.
            let name = win.widgets.iter().find(|(_, x)| **x == v).map(|(name, _)| name.clone());
            if let Some(name) = name {
                let shown = win.panel.as_deref().map(|p| p.trim_start_matches("output."));
                let own = name.trim_start_matches("output.").trim_start_matches("input.");
                if shown == Some(own)
                    && let Some(w) = app.window_mut(w)
                {
                    (w.panel_input, w.focus) = (name, crate::window::Focus::Panel);
                    app.redraw = true;
                }
            } else if app.window_of(v) == Some(w) {
                app.activate(w, v);
                app.focus_tabs(w);
            }
            Value::Null
        }
        "get_view_index" => {
            let v = ViewId(a.index(0) as u64);
            let found = win.group_of(v).or((win.widgets.get(crate::window::BLANK) == Some(&v)).then_some(0));
            let at = found.and_then(|g| win.groups[g].tabs.iter().position(|t| *t == v));
            let n = |i: Option<usize>| i.map_or(Value::Int(-1), Value::from);
            vec![n(found), n(at)].into()
        }
        "set_view_index" => {
            let v = ViewId(a.index(0) as u64);
            let group = a.index(1).min(win.groups.len() - 1);
            if win.group_of(v).is_some() {
                crate::cmd_window::move_view(app, w, v, group);
                let tabs = &mut app.window_mut(w).expect("known").groups[group].tabs;
                if let Some(from) = tabs.iter().position(|t| *t == v) {
                    tabs.remove(from);
                    let to = a.index(2).min(tabs.len());
                    tabs.insert(to, v);
                }
                app.redraw = true;
            }
            Value::Null
        }
        "new_file" => {
            let v = app.new_file(w);
            if !a.text(0).is_empty() {
                let syntax = a.text(0).to_owned();
                app.set_syntax(v, &syntax);
            }
            id_of_view(Some(v))
        }
        // Path, and flags: 1 has a position, 4 transient, 16 beside, 64 new, and
        // 256 in the background.
        "open_file" => {
            let flags = a.int(1, 0);
            let (path, at) = match flags & 1 {
                0 => (a.str(0)?, None),
                _ => parse_position(a.str(0)?),
            };
            let open = OpenFlags {
                transient: flags & 4 != 0,
                side_by_side: flags & 16 != 0,
                new_view: flags & 64 != 0,
                background: flags & 256 != 0,
                ..OpenFlags::default()
            };
            let v = app.open_file(w, Path::new(path), open);
            if let (Some(v), Some((line, col))) = (v, at) {
                app.go_to(v, line, col);
            }
            id_of_view(v)
        }
        "find_open_file" => {
            let path = Path::new(a.str(0)?);
            id_of_view(win.tabs().find(|v| app.buffer(*v).file.as_deref() == Some(path)))
        }
        "run_command" => {
            let name = a.str(0)?.to_owned();
            app.run_for_plugin(w, &name, a.get(1)).into()
        }
        "folders" => list(&win.side_bar.folders, |f| path_value(&f.path)),
        "project_file_name" => win.project_file.as_deref().map(path_value).into(),
        "project_data" => {
            let folders = &win.side_bar.folders;
            if win.project_file.is_none() && win.project.is_none() && folders.is_empty() {
                return Ok(Value::Null);
            }
            let mut data = win.project.clone().unwrap_or_default();
            if !folders.is_empty() || data.get("folders").is_some() {
                data.insert("folders", list(folders, |f| f.to_value()));
            }
            data.into()
        }
        "set_project_data" => {
            let base = win.project_file.as_ref().and_then(|p| p.parent()).map(Path::to_owned);
            let data = a.get(0).as_object().cloned();
            let folders = data.as_ref().and_then(|d| d.get("folders")).map_or(&[][..], Value::items);
            let folders = folders
                .iter()
                .filter_map(|f| crate::sidebar::Folder::from_value(f, base.as_deref()))
                .collect();
            let win = app.window_mut(w).expect("known");
            win.project = data;
            win.side_bar.folders = folders;
            app.project_changed(w);
            if let Some(p) = app.window(w).and_then(|w| w.project_file.clone()) {
                app.save_project(w, &p);
            }
            Value::Null
        }
        "extract_variables" => crate::exec::variables(app, w).into_iter().collect::<Map>().into(),
        "status_message" => {
            app.status(Some(w), a.text(0));
            Value::Null
        }
        "create_output_panel" => {
            let name = format!("output.{}", a.str(0)?);
            let v = app.widget(w, &name);
            app.set_text(v, "");
            id_of_view(Some(v))
        }
        // An output with an input below, and what gets the text of the input.
        "create_io_panel" => {
            let (output, input) = (format!("output.{}", a.str(0)?), format!("input.{}", a.str(0)?));
            let done = later(back, a.callback(1).ok_or("a function is missing")?);
            let (out, field) = (app.widget(w, &output), app.widget(w, &input));
            app.set_text(out, "");
            let submit = move |app: &mut App, text: String| done(app, vec![text.into()]);
            app.window_mut(w).expect("known").inputs.insert(input, Rc::new(submit));
            vec![id_of_view(Some(out)), id_of_view(Some(field))].into()
        }
        "find_io_panel" => {
            let name = a.str(0)?;
            let find = |kind: &str| win.widgets.get(&format!("{kind}.{name}")).copied();
            vec![id_of_view(find("output")), id_of_view(find("input"))].into()
        }
        "find_output_panel" => id_of_view(win.widgets.get(&format!("output.{}", a.str(0)?)).copied()),
        "destroy_output_panel" => {
            let name = format!("output.{}", a.str(0)?);
            if win.panel.as_deref() == Some(&name) {
                crate::cmd_window::hide_panel(app, w, false);
            }
            let input = format!("input.{}", a.str(0)?);
            let win = app.window_mut(w).expect("known");
            win.inputs.remove(&input);
            let gone = [win.widgets.remove(&name), win.widgets.remove(&input)];
            for v in gone.into_iter().flatten() {
                app.close_view(v);
            }
            Value::Null
        }
        "active_panel" => match &win.overlay {
            Some(o) if o.kind_name() == "input" => "input".into(),
            _ => win.panel.as_deref().into(),
        },
        "panels" => {
            let outputs = win.widgets.keys().filter(|k| k.starts_with("output."));
            let own = ["console", "find", "replace", "find_in_files"].into_iter().map(str::to_owned);
            let mut all: Vec<String> = own.chain(outputs.cloned()).collect();
            all.sort();
            strings(all)
        }
        // Items, selected index, placeholder, and what gets the index chosen
        // or -1, and the index highlighted.
        "show_quick_panel" => {
            let items: Vec<Item> = a.get(0).items().iter().map(quick_item).collect();
            let pick = a.callback(3).map(|id| Rc::new(later(back, id)));
            let cancel = pick.clone();
            let placeholder = a.text(2).to_owned();
            let watch = a.callback(4).map(|id| later(back, id));
            quick::show_with(
                app,
                w,
                &placeholder,
                items,
                a.index(1),
                Box::new(move |app, i| {
                    if let Some(f) = pick {
                        f(app, vec![i.into()]);
                    }
                }),
                watch.map(|f| Rc::new(move |app: &mut App, i: usize| f(app, vec![i.into()])) as _),
                Some(Box::new(move |app| {
                    if let Some(f) = cancel {
                        f(app, vec![Value::Int(-1)]);
                    }
                })),
            );
            Value::Null
        }
        // Caption, text, and what gets the text at the end, each change, and
        // when it is cancelled.
        "show_input_panel" => {
            let f = |i: usize| a.callback(i).map(|id| later(back, id));
            let (done, change, cancel) = (f(2), f(3), f(4));
            let (caption, text) = (a.text(0).to_owned(), a.text(1).to_owned());
            quick::input_with(
                app,
                w,
                &caption,
                &text,
                Box::new(move |app, text| {
                    if let Some(f) = done {
                        f(app, vec![text.into()]);
                    }
                }),
                change.map(|f| Rc::new(move |app: &mut App, text: String| f(app, vec![text.into()])) as _),
                Some(Box::new(move |app| {
                    if let Some(f) = cancel {
                        f(app, vec![]);
                    }
                })),
            );
            let input = app.window(w).and_then(|w| w.overlay.as_ref()).map(|o| o.input);
            if let Some(v) = input {
                app.select(v, vec![Region::caret(text.len())]);
            }
            id_of_view(input)
        }
        "layout" => win.layout.to_value(),
        "set_layout" => {
            let layout = Layout::from_value(a.get(0)).ok_or("not a layout")?;
            app.window_mut(w).expect("known").set_layout(layout);
            app.redraw = true;
            Value::Null
        }
        "is_sidebar_visible" => win.side_bar_visible.into(),
        "is_minimap_visible" => win.minimap_visible.into(),
        "is_status_bar_visible" => win.status_bar_visible.into(),
        "get_tabs_visible" => win.tabs_visible.into(),
        "set_visible" => {
            let on = a.bool(1, true);
            let win = app.window_mut(w).expect("known");
            match a.str(0)? {
                "sidebar" => win.side_bar_visible = on,
                "minimap" => win.minimap_visible = on,
                "status_bar" => win.status_bar_visible = on,
                "tabs" => win.tabs_visible = on,
                _ => return Err("nothing has that name".into()),
            }
            app.redraw = true;
            Value::Null
        }
        "bring_to_front" => {
            app.effects.push(Effect::BringToFront(w));
            Value::Null
        }
        "close" => {
            app.close_window(w);
            Value::Null
        }
        // Name, and whether definitions or uses are wanted.
        "lookup_symbol" => {
            let found = app.index.find(a.str(0)?, a.bool(1, true));
            list(&found, |l| {
                map! { "path" => path_value(&l.path), "row" => l.line, "col" => l.column }.into()
            })
        }
        _ => return Err("there is no such function".into()),
    })
}

fn quick_item(v: &Value) -> Item {
    let lines = |v: &Value| -> Vec<String> { v.items().iter().filter_map(Value::to_text).collect() };
    match v {
        Value::Object(_) => Item {
            label: v.str("trigger").unwrap_or("").into(),
            details: match v.get("details") {
                Some(d @ Value::Array(_)) => crate::complete::strip_tags(&lines(d).join("  ")),
                d => crate::complete::strip_tags(d.and_then(Value::as_str).unwrap_or("")),
            },
            annotation: v.str("annotation").unwrap_or("").into(),
            kind: v.get("kind").map_or(Kind::Ambiguous, crate::complete::kind_of),
        },
        Value::Array(_) => {
            let mut all = lines(v);
            let label = if all.is_empty() { String::new() } else { all.remove(0) };
            Item { details: all.join("  "), ..Item::new(label) }
        }
        v => Item::new(v.to_text().unwrap_or_default()),
    }
}

/// The word at a place, or else the punctuation or blanks on both sides.
fn word(rope: &Rope, at: usize, separators: &str) -> Range<usize> {
    let kind = |c: char| match c {
        '\n' => 0,
        c if c.is_whitespace() => 1,
        c if separators.contains(c) => 2,
        _ => 3,
    };
    let (l, r) = (rope.char_before(at).map(kind), rope.char_at(at).map(kind));
    if l == Some(0) && matches!(r, None | Some(0)) {
        return at..at;
    }
    let is_word = |k: Option<i32>| k == Some(3);
    let (mut start, mut end) = (at, at);
    if is_word(l) || !is_word(r) {
        while start > 0 && rope.char_before(start).map(kind) == l {
            start = rope.prev_char(start);
            if l == Some(0) {
                break;
            }
        }
    }
    if is_word(r) || !is_word(l) {
        while end < rope.len() && rope.char_at(end).map(kind) == r {
            end = rope.next_char(end);
            if r == Some(0) {
                break;
            }
        }
    }
    start..end
}

/// Text for a place, with blanks instead of tabs where the view wants that.
pub(crate) fn without_tabs(app: &App, v: ViewId, rope: &Rope, at: usize, text: &str) -> String {
    let settings = &app.view(v).settings;
    if !text.contains('\t') || !settings.bool("translate_tabs_to_spaces", false) {
        return text.to_owned();
    }
    expand_tabs(rope, at, text, app.view(v).options.tab_size.max(1))
}

pub(crate) fn expand_tabs(rope: &Rope, at: usize, text: &str, size: usize) -> String {
    let mut column = rope
        .text(rope.line_start(at)..at)
        .chars()
        .fold(0, |n, c| if c == '\t' { n + size - n % size } else { n + 1 });
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '\t' => {
                let n = size - column % size;
                out.extend(std::iter::repeat_n(' ', n));
                column += n;
            }
            '\n' => {
                out.push(c);
                column = 0;
            }
            c => {
                out.push(c);
                column += 1;
            }
        }
    }
    out
}

fn separators(app: &App, v: ViewId, given: &str) -> String {
    match given {
        "" => app
            .view(v)
            .settings
            .str("word_separators")
            .unwrap_or("./\\()\"'-:,.;<>~!@#$%^&*|+=[]{}`~?")
            .into(),
        s => s.to_owned(),
    }
}

/// Changes text as one step, or as part of the command that is running.
fn change(app: &mut App, v: ViewId, changes: Vec<(Range<usize>, Vec<u8>)>) {
    let f = |app: &mut App| {
        let before = app.view(v).selection.clone();
        let batch = app.edit_all(v, &changes);
        if !batch.is_empty() {
            app.set_selection(v, before.map(|r| batch.map_replaced(r)));
        }
        true
    };
    if app.buffer(v).is_in_step() {
        f(app);
    } else {
        app.step(v, "", &Value::Null, f);
    }
}

fn finder(pattern: &str, flags: i64) -> Result<Finder, String> {
    Finder::new(pattern, FindFlags { regex: flags & 1 == 0, case: flags & 2 == 0, word: flags & 4 != 0 })
}

/// What "auto" stands for now. Color schemes with their path, as plugins read
/// the file.
fn auto_setting(app: &App, settings: &Settings, key: &str) -> Value {
    let name = app.prefs.resolve_auto(settings, key);
    let path = app.prefs.packages.named(&name).into_iter().next();
    path.filter(|_| key == "color_scheme").unwrap_or(name).into()
}

fn view_call(app: &mut App, back: &Rc<dyn Callbacks>, v: ViewId, method: &str, a: &Args) -> Res {
    let rope = app.rope(v);
    let places = Places::new(&rope);
    let at = |i: usize| byte(&places, a.int(i, 0));
    let point = |b: usize| Value::from(rope.byte_to_char(b));
    let both = |r: Range<usize>| from_range(&places, &r);
    Ok(match method {
        "buffer_id" => (app.buffer(v).id.0 as i64).into(),
        "window" => {
            let owner = |w: &&crate::window::Window| w.widgets.values().any(|x| *x == v);
            id_of_window(app.window_of(v).or_else(|| app.windows.iter().find(owner).map(|w| w.id)))
        }
        "file_name" => app.buffer(v).file.as_deref().map(path_value).into(),
        "name" => {
            // Without the first line of the text, which tabs show instead.
            app.buffer(v).name.as_str().into()
        }
        "set_name" => {
            app.buffer_mut(v).name = a.text(0).to_owned();
            app.redraw = true;
            Value::Null
        }
        "element" => app.view(v).element.as_deref().into(),
        "is_dirty" => (app.buffer(v).is_dirty() && !app.buffer(v).scratch).into(),
        "is_loading" => app.buffer(v).loading.into(),
        "set_reference_document" | "reset_reference_document" => {
            let text = (method == "set_reference_document").then(|| remex_text::Rope::from(a.text(0)));
            app.buffer_mut(v).set_reference(|r| r.given = text);
            app.redraw = true;
            Value::Null
        }
        // Changed lines, and what was there before.
        "changes" => {
            let old = crate::cmd_diff::reference(app, v).cloned().unwrap_or_default();
            let range = |r: &Rope, l: &Range<usize>| r.line_to_byte(l.start)..r.line_to_byte(l.end);
            list(crate::cmd_diff::hunks(app, v), |h| {
                map! {
                    "region" => both(range(&rope, &h.new)), "old" => old.text(range(&old, &h.old))
                }
                .into()
            })
        }
        "is_read_only" => app.buffer(v).read_only.into(),
        "set_read_only" => {
            app.buffer_mut(v).read_only = a.bool(0, true);
            Value::Null
        }
        "is_scratch" => app.buffer(v).scratch.into(),
        "set_scratch" => {
            app.buffer_mut(v).scratch = a.bool(0, true);
            app.redraw = true;
            Value::Null
        }
        // Nothing tells the encoding of a text that is all ASCII.
        "encoding" => match app.buffer(v).encoding.name() {
            "UTF-8" if rope.len() == rope.char_len() => "Undefined".into(),
            name => name.into(),
        },
        "set_encoding" => {
            app.buffer_mut(v).encoding = Encoding::from_name(a.str(0)?).ok_or("unknown encoding")?;
            Value::Null
        }
        "line_endings" => app.buffer(v).line_ending.name().into(),
        "set_line_endings" => {
            app.buffer_mut(v).line_ending = LineEnding::from_name(a.str(0)?).ok_or("unknown line ending")?;
            Value::Null
        }
        "size" => rope.char_len().into(),
        "is_page" => app.is_page(v).into(),
        "set_page" => {
            app.set_page(v, a.text(0));
            Value::Null
        }
        "show_in_page" => {
            app.show_in_page(v, a.str(0)?, a.bool(1, false));
            Value::Null
        }
        // Up to a position, or all: in UTF-8 and in UTF-16.
        "code_units" => {
            let end = a.get(0).as_i64().map_or(rope.len(), |n| byte(&places, n));
            let wide = rope.text(0..end).chars().map(char::len_utf16).sum::<usize>();
            vec![end.into(), wide.into()].into()
        }
        "find_all_results" => list(crate::exec::results(app, v), |r| {
            vec![path_value(&r.file), r.line.into(), r.column.into(), r.message.into()].into()
        }),
        "change_count" => (app.buffer(v).change_count as i64).into(),
        "substr" => {
            let r = region(&places, a.get(0))?;
            let single = !matches!(a.get(0), Value::Array(_));
            let range = if single { r.a..rope.next_char(r.a) } else { r.range() };
            match a.int(0, 0) {
                n if single && (n < 0 || n as usize >= rope.char_len()) => "\0".into(),
                _ => rope.text(range).into(),
            }
        }
        "insert" => {
            let (n, at) = (a.int(0, 0), at(0));
            if n < 0 || n as usize > rope.char_len() {
                return Ok(0i64.into());
            }
            let text = without_tabs(app, v, &rope, at, a.str(1)?);
            change(app, v, vec![(at..at, text.as_bytes().to_vec())]);
            text.chars().count().into()
        }
        "replace" => {
            let r = region(&places, a.get(0))?;
            let ends = a.get(0).items().iter().filter_map(Value::as_i64);
            if ends.min().is_some_and(|from| from > rope.char_len() as i64) {
                return Ok(Value::Null);
            }
            let text = without_tabs(app, v, &rope, r.begin(), a.str(1)?);
            change(app, v, vec![(r.range(), text.into_bytes())]);
            Value::Null
        }
        "erase" => {
            change(app, v, vec![(region(&places, a.get(0))?.range(), vec![])]);
            Value::Null
        }
        // Several changes at once, as `[region, text]`.
        "edit" => {
            let one = |c: &Value| -> Result<_, String> {
                let c = c.items();
                let text = c.get(1).and_then(Value::as_str).ok_or("a change has a region and a text")?;
                Ok((region(&places, &c[0])?.range(), text.as_bytes().to_vec()))
            };
            let mut changes: Vec<(Range<usize>, Vec<u8>)> = vec![];
            for c in a.get(0).items() {
                let c = one(c)?;
                // They mostly come in order.
                let at = changes.partition_point(|x| (x.0.start, x.0.end) <= (c.0.start, c.0.end));
                changes.insert(at, c);
            }
            if changes.windows(2).any(|w| w[1].0.start < w[0].0.end) {
                return Err("changes must not overlap".into());
            }
            let can = !app.buffer(v).read_only;
            change(app, v, changes);
            can.into()
        }
        "sel" => list(&*app.view(v).selection, |r| from_region(&places, r)),
        "sel_at" => app.view(v).selection.get(a.index(0)).map(|r| from_region(&places, r)).into(),
        "set_sel" => {
            let new = regions(&places, a.get(0))?;
            if app.buffer(v).is_in_step() {
                app.select(v, new);
            } else {
                app.step(v, "", &Value::Null, |app| {
                    app.select(v, new);
                    true
                });
            }
            app.redraw = true;
            Value::Null
        }
        "line" | "full_line" => {
            let r = region(&places, a.get(0))?;
            let mut end = rope.line_end(r.end());
            if method == "full_line" {
                end = rope.next_char(end);
            }
            outside(&rope, a.get(0), rope.line_start(r.begin())..end)
        }
        "lines" | "split_by_newlines" => {
            let r = region(&places, a.get(0))?;
            let whole = method == "lines";
            let mut out = Vec::new();
            let (first, last) = (rope.byte_to_line(r.begin()), rope.byte_to_line(r.end()));
            for line in first..=last {
                let start = rope.line_to_byte(line);
                let (mut s, mut e) = (start, rope.line_end(start));
                if !whole {
                    (s, e) = (s.max(r.begin()), e.min(r.end()));
                }
                // What only touches the start of a line does not have it.
                if line == first || start < r.end() {
                    out.push(both(s..e));
                }
            }
            out.into()
        }
        "word" => {
            let r = region(&places, a.get(0))?;
            let s = separators(app, v, "");
            let (l, e) = (word(&rope, r.begin(), &s), word(&rope, r.end(), &s));
            let beyond = a.get(0).as_i64().is_some_and(|at| at < 0 || at > rope.char_len() as i64);
            let found = match r.is_empty() {
                true if beyond => r.range(),
                true => l,
                false => l.start.min(r.begin())..e.end.max(r.end()),
            };
            outside(&rope, a.get(0), found)
        }
        "classify" => match a.int(0, 0) {
            // An empty line beside the text, for Sublime Text.
            i if i < 0 || i > rope.char_len() as i64 => 3520.into(),
            _ => motion::classify(&rope, at(0), &separators(app, v, ""), &app.view(v).options.sub_separators)
                .into(),
        },
        "find_by_class" => {
            let s = separators(app, v, a.text(3));
            let asked = a.int(0, 0);
            if (asked < 0 || asked > rope.char_len() as i64)
                && is_class(app, v, &rope, at(0), a.int(2, 0), &s)
            {
                return Ok(point(at(0)));
            }
            point(motion::find_class(
                &rope,
                at(0),
                a.bool(1, true),
                a.int(2, 0),
                &s,
                &app.view(v).options.sub_separators,
            ))
        }
        "expand_by_class" => {
            let r = region(&places, a.get(0))?;
            let (classes, s) = (a.int(1, 0), separators(app, v, a.text(2)));
            let outside = a.get(0).as_i64().is_some_and(|at| at < 0 || at > rope.char_len() as i64);
            if outside && is_class(app, v, &rope, r.a, classes, &s) {
                return Ok(both(r.range()));
            }
            let start =
                motion::find_class(&rope, r.begin(), false, classes, &s, &app.view(v).options.sub_separators);
            let end =
                motion::find_class(&rope, r.end(), true, classes, &s, &app.view(v).options.sub_separators);
            both(start..end)
        }
        "rowcol" => {
            let at = at(0);
            let (line, start) = (rope.byte_to_line(at), rope.line_start(at));
            vec![line.into(), (rope.byte_to_char(at) - rope.byte_to_char(start)).into()].into()
        }
        // The same with columns in bytes or in units of UTF-16.
        "rowcol_utf8" | "rowcol_utf16" => {
            let at = at(0);
            let start = rope.line_start(at);
            let col = match method {
                "rowcol_utf8" => at - start,
                _ => rope.text(start..at).encode_utf16().count(),
            };
            vec![rope.byte_to_line(at).into(), col.into()].into()
        }
        "text_point" => {
            let row = a.index(0);
            if row >= rope.line_count() {
                return Ok(rope.char_len().into());
            }
            let start = rope.byte_to_char(rope.line_to_byte(row));
            let at = (start + a.index(1)).min(rope.char_len());
            // Columns beyond the end of a line lead to its end, if asked.
            let end = rope.byte_to_char(rope.line_end(rope.line_to_byte(row)));
            if a.bool(2, false) { at.min(end) } else { at }.into()
        }
        "text_point_utf8" | "text_point_utf16" => {
            if a.index(0) >= rope.line_count() {
                return Ok(rope.char_len().into());
            }
            let start = rope.line_to_byte(a.index(0));
            let end = rope.line_end(start);
            if method == "text_point_utf8" {
                return Ok(point(rope.floor_char((start + a.index(1)).min(end))));
            }
            let mut left = a.index(1);
            let line = rope.text(start..end);
            let before = line.chars().take_while(|c| {
                let fits = left >= c.len_utf16();
                left = left.saturating_sub(c.len_utf16());
                fits
            });
            (rope.byte_to_char(start) + before.count()).into()
        }
        // Pattern, start, and flags: 1 literal, 2 ignore case, 4 whole words,
        // 8 backwards, 16 around the end.
        "find" => {
            let (from, flags) = (at(1), a.int(2, 0));
            let f = finder(a.str(0)?, flags)?;
            let (all, around) = (0..rope.len(), flags & 16 != 0);
            let found = if flags & 8 != 0 {
                f.prev(&rope, 0..from).or_else(|| f.prev(&rope, all).filter(|_| around))
            } else {
                f.next(&rope, from..rope.len()).or_else(|| f.next(&rope, all).filter(|_| around))
            };
            found.map(both).into()
        }
        // Pattern, flags, format for what is extracted, and region.
        "find_all" => {
            let f = finder(a.str(0)?, a.int(1, 0))?;
            let within = match a.get(3) {
                Value::Null => 0..rope.len(),
                r => region(&places, r)?.range(),
            };
            let found = f.all(&rope, within, 1_000_000);
            let ranges = list(&found, |r| both(r.clone()));
            match a.get(2).as_str() {
                Some(format) => {
                    vec![ranges, list(&found, |r| f.replacement(&rope, r, format, false).into())].into()
                }
                None => ranges,
            }
        }
        "visible_region" => both(app.view(v).visible_range(&rope)),
        "show" | "show_at_center" => {
            let r = region(&places, a.get(0))?;
            app.view_mut(v).show(&rope, r.b, method == "show_at_center");
            app.redraw = true;
            Value::Null
        }
        "viewport_position" => {
            let (x, y) = app.view(v).scroll;
            vec![f64::from(x).into(), y.into()].into()
        }
        "window_position" => {
            let (x, y) = app.view(v).origin;
            vec![f64::from(x).into(), f64::from(y).into()].into()
        }
        "set_viewport_position" => {
            let n = |i: usize| a.get(0).items().get(i).and_then(Value::as_f64).unwrap_or(0.0);
            let view = app.view_mut(v);
            view.scroll = (n(0) as f32, n(1));
            if !a.bool(1, true) {
                view.shown_y = view.scroll.1;
            }
            view.clamp_scroll();
            app.redraw = true;
            Value::Null
        }
        "viewport_extent" => {
            let (w, h) = app.view(v).size;
            vec![f64::from(w).into(), f64::from(h).into()].into()
        }
        "layout_extent" => {
            let view = app.view(v);
            vec![f64::from(view.content_width()).into(), view.content_height().into()].into()
        }
        "line_height" => f64::from(app.view(v).line_height()).into(),
        "em_width" => f64::from(app.view(v).measure().em()).into(),
        "text_to_layout" => {
            let (row, x) = app.view(v).locate(&rope, at(0));
            vec![f64::from(x).into(), app.view(v).row_top(row).into()].into()
        }
        "layout_to_text" => {
            let n = |i: usize| a.get(0).items().get(i).and_then(Value::as_f64).unwrap_or(0.0);
            let view = app.view(v);
            let row = view.row_at(n(1).max(0.0)) as usize;
            point(view.hit_row(&rope, row.min(view.row_count() - 1), n(0) as f32, false))
        }
        "scope_name" => scope_string(scopes(app, v, a, at(0))).into(),
        "match_selector" => {
            let scopes = scopes(app, v, a, at(0));
            Selector::new(a.str(1)?).matches(scopes).into()
        }
        "score_selector" => score(scopes(app, v, a, at(0)), a.str(1)?),
        "style" => {
            let scheme = app.prefs.scheme(&app.view(v).settings);
            let colors = scheme.colors().into_iter();
            let colors: Map = colors.map(|(name, c)| (name.to_owned(), Value::from(hex(c)))).collect();
            colors.into()
        }
        "style_for_scope" => {
            let scheme = app.prefs.scheme(&app.view(v).settings);
            let scopes = ScopeStack::parse(a.str(0)?);
            let s = scheme.style(scopes);
            let (file, line, column) = scheme.source(scopes).unwrap_or(("", -1, -1));
            let mut style = map! {
                "foreground" => hex(s.fg), "bold" => s.bold, "italic" => s.italic,
                "source_file" => file, "source_line" => line, "source_column" => column
            };
            // These are only there if the scheme has them.
            if let Some(bg) = s.bg {
                style.insert("background", hex(bg));
            }
            for (name, is) in [
                ("glow", s.glow),
                ("underline", s.underline),
                ("stippled_underline", s.stippled),
                ("squiggly_underline", s.squiggly),
            ] {
                if is {
                    style.insert(name, true);
                }
            }
            style.into()
        }
        "extract_scope" => both(match at(0) {
            at if at == rope.len() => 0..at,
            at => crate::cmd_select::scope_range(app, v, at),
        }),
        "find_by_selector" => {
            let selector = Selector::new(a.str(0)?);
            let mut out: Vec<Range<usize>> = Vec::new();
            let mut from = 0;
            for (end, s) in app.buffer_mut(v).scopes_in(0..rope.len()) {
                if from < end && selector.matches(s) {
                    match out.last_mut() {
                        Some(last) if last.end == from => last.end = end,
                        _ => out.push(from..end),
                    }
                }
                from = end;
            }
            list(out, both)
        }
        "extract_tokens_with_scopes" => {
            let r = region(&places, a.get(0))?;
            let line = rope.line_start(r.begin());
            let mut from = line;
            let mut out = Vec::new();
            for (end, s) in app.buffer_mut(v).scopes_in(line..r.end().max(rope.next_char(r.begin()))) {
                // No token goes on in the next line.
                while from < end {
                    let to = end.min(rope.next_char(rope.line_end(from)));
                    if to > r.begin() {
                        out.push(vec![both(from..to), scope_string(s).into()].into());
                    }
                    from = to;
                }
            }
            Value::Array(out)
        }
        "indentation_level" | "indented_region" => {
            let o = &app.view(v).options;
            let columns = |line: usize| {
                let start = rope.line_to_byte(line);
                let text = rope.text(start..rope.line_end(start));
                (!text.trim().is_empty()).then(|| motion::indent_columns(&text, o.tab_size))
            };
            let line = rope.byte_to_line(at(0));
            let level = columns(line).unwrap_or(0);
            if method == "indentation_level" {
                return Ok((level / o.tab_size.max(1)).into());
            }
            // Empty lines belong to what follows.
            let below = (line..rope.line_count()).take(1000).find_map(columns).unwrap_or(0);
            if level == 0 && below == 0 {
                let start = rope.line_to_byte(line);
                return Ok(both(start..start));
            }
            let level = level.max(below);
            let deep = |l: usize| columns(l).is_none_or(|c| c >= level);
            let (mut first, mut last) = (line, line);
            while first > 0 && deep(first - 1) {
                first -= 1;
            }
            while last + 1 < rope.line_count() && deep(last + 1) {
                last += 1;
            }
            while last > line && columns(last).is_none() {
                last -= 1;
            }
            both(rope.line_to_byte(first)..rope.next_char(rope.line_end(rope.line_to_byte(last))))
        }
        "meta_info" => {
            let scopes = app.buffer_mut(v).scope_at(at(1));
            let key = a.str(0)?;
            let mut value = app.prefs.metadata.get(key, scopes).cloned().unwrap_or_default();
            match (&mut value, key) {
                (Value::Array(vars), "shellVariables") => {
                    vars.sort_by(|a, b| a.str("name").cmp(&b.str("name")));
                }
                (Value::Null, "shellVariables") => value = Value::Array(vec![]),
                _ => {}
            }
            value
        }
        "syntax" => app.prefs.syntaxes.by_path(app.buffer(v).syntax()).map(syntax_value).into(),
        "assign_syntax" => {
            let name = a.str(0)?;
            if name.starts_with("scope:") && app.prefs.syntaxes.by_any_name(name).is_none() {
                return Err("unknown syntax".into());
            }
            app.set_syntax(v, name);
            Value::Null
        }
        "symbols" => list(app.symbols(v), |(name, s)| {
            let kind = Kind::of_scope(&scope_names(s.scope));
            let start = rope.line_to_byte(s.line.min(rope.line_count() - 1));
            let kind = crate::complete::kind_number(kind);
            vec![both(start + s.start..start + s.end), name.into(), kind.into()].into()
        }),
        "references" => list(app.references(v), |(name, s)| {
            let start = rope.line_to_byte(s.line.min(rope.line_count() - 1));
            vec![both(start + s.start..start + s.end), name.into()].into()
        }),
        "context_backtrace" => {
            let at = at(0);
            let b = app.buffer_mut(v);
            list(b.highlighter.contexts_at(&b.rope, at), |(name, file, line, column)| {
                vec![name.into(), file.into(), (line as i64).into(), (column as i64).into()].into()
            })
        }
        "get_setting" => app.view(v).settings.get(a.str(0)?).cloned().unwrap_or_else(|| a.get(1).clone()),
        "has_setting" => app.view(v).settings.get(a.str(0)?).is_some().into(),
        "set_setting" => {
            let key = a.str(0)?.to_owned();
            // Listeners may set what they hear about again.
            if app.view(v).settings.own().get(&key) == Some(a.get(1)) {
                return Ok(false.into());
            }
            app.view_mut(v).settings.set(&key, a.get(1).clone());
            app.view_setting_changed(v, &key);
            true.into()
        }
        "erase_setting" => {
            let key = a.str(0)?.to_owned();
            if app.view(v).settings.own().get(&key).is_none() {
                return Ok(false.into());
            }
            app.view_mut(v).settings.erase(&key);
            app.view_setting_changed(v, &key);
            true.into()
        }
        "settings" => Value::Object(Settings::flatten(&app.view(v).settings)),
        // Key, regions, scope, icon, flags, annotations.
        "add_regions" => {
            let mut regions = regions(&places, a.get(1))?;
            // Annotations belong to regions by their order.
            let over: Vec<_> = a.get(1).items().iter().map(|r| over(&rope, r)).collect();
            let inside = over.iter().all(|o| *o == (0, 0));
            if a.get(5).items().is_empty() && !regions.is_empty() && inside {
                regions = crate::region::Selection::new(regions).to_vec();
            }
            let mut over = over;
            if !inside && a.get(5).items().is_empty() {
                let mut all: Vec<_> = regions.into_iter().zip(over).collect();
                all.sort_by_key(|(r, o)| (r.begin(), o.0.min(o.1), r.end()));
                (regions, over) = all.into_iter().unzip();
            }
            let set = RegionSet {
                regions,
                scope: a.text(2).to_owned(),
                icon: a.text(3).to_owned(),
                flags: a.int(4, 0) as u32,
                annotations: (a.get(5).items().iter())
                    .filter_map(Value::as_str)
                    .map(crate::complete::strip_tags)
                    .collect(),
                over: if inside { Vec::new() } else { over },
            };
            app.view_mut(v).regions.insert(a.str(0)?.to_owned(), set);
            app.redraw = true;
            Value::Null
        }
        "get_regions" => {
            let set = app.view(v).regions.get(a.str(0)?);
            let set = set.map_or((&[][..], &[][..]), |s| (&s.regions, &s.over));
            let mut over = set.1.iter();
            list(set.0, |r| {
                let (a, b) = over.next().copied().unwrap_or_default();
                let chars = |at: usize, more: i64| Value::from(rope.byte_to_char(at) as i64 + more);
                vec![chars(r.a, a), chars(r.b, b)].into()
            })
        }
        "erase_regions" => {
            app.redraw |= app.view_mut(v).regions.remove(a.str(0)?).is_some();
            Value::Null
        }
        "set_status" => {
            let (key, text) = (a.str(0)?.to_owned(), a.text(1).to_owned());
            let status = &mut app.view_mut(v).status;
            match text.is_empty() {
                true => drop(status.remove(&key)),
                false => drop(status.insert(key, text)),
            }
            app.redraw = true;
            Value::Null
        }
        "get_status" => app.view(v).status.get(a.str(0)?).map_or("", |s| s).into(),
        "erase_status" => {
            app.redraw |= app.view_mut(v).status.remove(a.str(0)?).is_some();
            Value::Null
        }
        "fold" | "unfold" => {
            let given = match a.get(0) {
                Value::Array(r) if r.first().is_some_and(|x| matches!(x, Value::Array(_))) => {
                    regions(&places, a.get(0))?
                }
                Value::Array(r) if r.is_empty() => vec![],
                r => vec![region(&places, r)?],
            };
            let ranges: Vec<_> = given.iter().map(Region::range).collect();
            app.redraw = true;
            match method {
                "fold" => app.view_mut(v).fold(&rope, ranges).into(),
                _ => list(app.view_mut(v).unfold(&rope, &ranges), both),
            }
        }
        "auto_setting" => auto_setting(app, &app.view(v).settings, a.str(0)?),
        "clear_undo_stack" => {
            app.buffer_mut(v).clear_history();
            Value::Null
        }
        "extract_completions" => {
            let at = match a.int(1, -1) {
                n if n < 0 => app.view(v).selection.last().b,
                n => rope.char_to_byte(n as usize).min(rope.len()),
            };
            let words = crate::complete::words(app, v, a.str(0)?, at);
            strings(words.iter().map(|c| c.trigger.as_str()))
        }
        "hide_lines" => {
            let lines = regions(&places, a.get(0))?;
            app.view_mut(v).hide_lines(&rope, lines.iter().map(Region::range).collect());
            app.redraw = true;
            Value::Null
        }
        "hidden_lines" => list(app.view(v).hidden_lines(), |r| both(r.clone())),
        // What the options leave out stays as it is.
        "set_columns" => {
            let o = a.get(0);
            let view = app.view_mut(v);
            let mut columns = view.columns().cloned().filter(|_| !matches!(o, Value::Null));
            if let Some(separator) = o.str("separator").and_then(|s| s.bytes().next()) {
                columns.get_or_insert_default().separator = separator;
            }
            if let Some(c) = &mut columns {
                if let Some(quote) = o.str("quote") {
                    c.quote = quote.bytes().next();
                }
                if let Some(widths) = o.get("widths") {
                    c.widths = widths.items().iter().map(|w| w.as_f64().unwrap_or(0.0) as f32).collect();
                }
                if let Some(right) = o.get("right") {
                    c.right = right
                        .items()
                        .iter()
                        .filter_map(|n| usize::try_from(n.as_i64()?).ok()?.checked_sub(1))
                        .collect();
                }
                if let Some(gap) = o.get("gap").and_then(Value::as_f64) {
                    c.gap = gap.max(0.0) as f32;
                }
                if let Some(plain) = o.get("plain") {
                    c.plain.clear();
                    for p in plain.items() {
                        let column = p.items().get(1).and_then(Value::as_i64).unwrap_or(1).max(1);
                        let r = region(&places, p.items().first().unwrap_or(p))?.range();
                        let at = c.plain.partition_point(|p| p.0.start <= r.start);
                        c.plain.insert(at, (r, column as usize - 1));
                    }
                }
            }
            view.set_columns(columns);
            app.redraw = true;
            Value::Null
        }
        "folded_regions" => list(app.view(v).folds(), |r| both(r.clone())),
        // Key, phantoms as `[id, region, html, place]`, and what gets clicked
        // links together with the id.
        "set_phantoms" => {
            let navigate = a.callback(2).map(|id| later(back, id));
            let navigate: Option<Navigate> = navigate.map(|f| {
                Rc::new(move |app: &mut App, id: u64, href: &str| {
                    f(app, vec![(id as i64).into(), href.into()])
                }) as _
            });
            let key: Rc<str> = a.str(0)?.into();
            let phantom = |p: &Value| -> Result<Phantom, String> {
                let p = p.items();
                let get = |i: usize| p.get(i).unwrap_or(&Value::Null);
                Ok(Phantom {
                    id: get(0).as_i64().ok_or("a phantom has an id")? as u64,
                    key: key.clone(),
                    region: region(&places, get(1))?,
                    html: get(2).as_str().unwrap_or("").into(),
                    place: Place::new(get(3).as_i64().unwrap_or(0)),
                    on_navigate: navigate.clone(),
                    size: None,
                    under: None,
                })
            };
            let new = a.get(1).items().iter().map(phantom).collect::<Result<Vec<_>, _>>()?;
            app.view_mut(v).set_phantoms(&rope, &key, new);
            app.redraw = true;
            Value::Null
        }
        // Where phantoms are now, by their ids.
        "query_phantoms" => {
            let all = app.view(v).phantoms();
            let find = |id: &Value| all.iter().find(|p| Some(p.id as i64) == id.as_i64());
            let nowhere = || Value::from(vec![(-1).into(), (-1).into()]);
            let ids = a.get(0).items().iter();
            ids.map(|id| find(id).map_or_else(nowhere, |p| from_region(&places, &p.region)))
                .collect::<Vec<_>>()
                .into()
        }
        // Content, place, width, height, and what gets links and the end.
        "show_popup" => {
            app.hide_popup();
            let place = a.int(1, -1);
            let place = if place < 0 { app.view(v).selection.first().b } else { byte(&places, place) };
            let size = |i: usize, default: f64| a.get(i).as_f64().unwrap_or(default) as f32;
            let navigate = a.callback(4).map(|id| later(back, id));
            let hide = a.callback(5).map(|id| later(back, id));
            app.popup = Some(Popup {
                view: v,
                at: place,
                html: a.text(0).to_owned(),
                max_width: size(2, 320.0),
                max_height: size(3, 240.0),
                above: a.bool(6, false),
                on_navigate: navigate
                    .map(|f| Rc::new(move |app: &mut App, href: &str| f(app, vec![href.into()])) as _),
                on_hide: hide.map(|f| Rc::new(move |app: &mut App| f(app, vec![])) as _),
            });
            app.redraw = true;
            Value::Null
        }
        "update_popup" => {
            if let Some(p) = app.popup.as_mut().filter(|p| p.view == v) {
                p.html = a.text(0).to_owned();
                app.redraw = true;
            }
            Value::Null
        }
        "hide_popup" => {
            app.hide_popup();
            Value::Null
        }
        "is_popup_visible" => app.popup.as_ref().is_some_and(|p| p.view == v).into(),
        "is_auto_complete_visible" => app.completions.is_visible(v).into(),
        "run_command" => {
            let name = a.str(0)?.to_owned();
            app.run_quietly(app.window_of(v), Some(v), &name, a.get(1)).into()
        }
        "overwrite_status" => app.view(v).overwrite.into(),
        "set_overwrite_status" => {
            app.view_mut(v).overwrite = a.bool(0, true);
            app.redraw = true;
            Value::Null
        }
        "command_history" => match app.buffer(v).history(a.int(0, 0), !a.bool(1, false)) {
            Some((name, args, repeat)) => vec![name.into(), args, repeat.into()].into(),
            None => vec!["".into(), Value::Null, Value::Int(0)].into(),
        },
        "retarget" => {
            app.buffer_mut(v).file = Some(PathBuf::from(a.str(0)?));
            app.redraw = true;
            Value::Null
        }
        "clones" => {
            list(app.views_of(app.buffer(v).id).into_iter().filter(|x| *x != v), |x| (x.0 as i64).into())
        }
        "close" => {
            let dirty = app.buffer(v).is_dirty() && !app.buffer(v).scratch;
            match dirty {
                true => app.close_views(vec![v], Box::new(|_| {})),
                false => app.close_view(v),
            }
            (!dirty).into()
        }
        _ => return Err("there is no such function".into()),
    })
}
