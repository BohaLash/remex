//! Menus from `.sublime-menu` files, ready for the platform to show.

use remex_config::{Map, Value};
use remex_editor::keymap::Key;
use remex_editor::{App, WindowId, quick};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuItem {
    pub caption: String,
    pub id: String,
    pub command: String,
    pub args: Value,
    pub children: Vec<MenuItem>,
    pub separator: bool,
    pub checked: bool,
    pub disabled: bool,
    /// The key for it, if it is a single one.
    pub key: Option<Key>,
    /// All keys for it, as text.
    pub keys: String,
}

impl MenuItem {
    pub(crate) fn new(caption: impl Into<String>, command: &str, args: &[(&str, Value)]) -> MenuItem {
        MenuItem {
            caption: caption.into(),
            command: command.into(),
            args: crate::ui::args(args),
            ..Default::default()
        }
    }
}

/// Merges the menu files of a name from all packages.
pub fn load(app: &mut App, name: &str) -> Vec<MenuItem> {
    let mut out = Vec::new();
    for path in app.prefs.packages.named(&format!("{name}.sublime-menu")) {
        if let Some(v) = app.prefs.packages.read_json(&path) {
            merge(&mut out, v.items());
        }
    }
    let mut out: Vec<MenuItem> = out.into_iter().flat_map(|m| expand(app, m)).collect();
    if name == "Main" && cfg!(not(target_os = "macos")) {
        crate::float::own_menus(app, &mut out);
    }
    name_items(app, &mut out);
    tidy(&mut out);
    disable(app, &mut out);
    out
}

/// Plugins know the names of their commands. Without one there is nothing to show.
fn name_items(app: &mut App, items: &mut Vec<MenuItem>) {
    for m in items.iter_mut() {
        if m.caption.is_empty() && !m.command.is_empty() {
            m.caption = app.caption(&m.command, &m.args).unwrap_or_default();
        }
        name_items(app, &mut m.children);
    }
    items.retain(|m| m.separator || !m.caption.is_empty() || !m.children.is_empty());
}

/// Asks plugins which of their commands make sense now.
fn disable(app: &mut App, items: &mut [MenuItem]) {
    for m in items {
        if m.children.is_empty() && !m.command.is_empty() {
            m.disabled |= !app.is_enabled(&m.command, &m.args);
        }
        disable(app, &mut m.children);
    }
}

fn merge(into: &mut Vec<MenuItem>, items: &[Value]) {
    // Entries go behind the section or item with the same id.
    let mut at = into.len();
    for v in items {
        let caption = quick::caption(v.str("caption").unwrap_or("")).into_owned();
        let command = v.str("command").unwrap_or("").to_owned();
        let own = v.str("id").map(str::to_owned);
        let id = own.clone().unwrap_or_else(|| caption.to_lowercase());
        let separator = caption == "-";
        let children = v.get("children").map_or(&[][..], Value::items);
        let known = into.iter().position(|m| {
            (own.is_some() || !children.is_empty())
                && m.id == id
                && m.separator == separator
                && !id.is_empty()
        });
        if let Some(i) = known {
            merge(&mut into[i].children, children);
            if !caption.is_empty() && !separator {
                into[i].caption = caption;
            }
            // What follows a known separator belongs to its section.
            at = match separator {
                true => into[i + 1..].iter().position(|m| m.separator).map_or(into.len(), |n| i + 1 + n),
                false => i + 1,
            };
            continue;
        }
        let mut item = MenuItem {
            caption: caption.replace('&', ""),
            id,
            command,
            args: v.get("args").cloned().unwrap_or_default(),
            separator,
            ..MenuItem::default()
        };
        merge(&mut item.children, children);
        into.insert(at, item);
        at += 1;
    }
}

/// Fills in lists such as recent files, key bindings and check marks.
fn expand(app: &mut App, mut m: MenuItem) -> Vec<MenuItem> {
    let path_items = |list: &[std::path::PathBuf], command: &str| {
        let item = |(i, p): (usize, &std::path::PathBuf)| {
            MenuItem::new(p.display().to_string(), command, &[("index", Value::Int(i as i64))])
        };
        list.iter().enumerate().take(12).map(item).collect::<Vec<_>>()
    };
    match m.command.as_str() {
        "$recent_files" => return path_items(&app.recent_files, "open_recent_file"),
        "$recent_folders" => return path_items(&app.recent_folders, "open_recent_folder"),
        "$recent_projects" => {
            return path_items(&app.recent_projects, "open_recent_project_or_workspace");
        }
        "$spelling" => return spelling(app),
        "$file_types" => {
            m.command.clear();
            m.children = syntaxes(app);
            return vec![m];
        }
        "$build_systems" => {
            m.command.clear();
            let Some(w) = app.active_window else { return vec![m] };
            let now = app.window(w).map_or("", |w| &w.build_system[..]);
            let mut auto = MenuItem::new("Automatic", "set_build_system", &[("file", "".into())]);
            auto.checked = now.is_empty();
            m.children = vec![auto, MenuItem { separator: true, ..MenuItem::default() }];
            for s in remex_editor::exec::systems(app, w) {
                let mut item = MenuItem::new(s.name, "set_build_system", &[("file", s.path.as_str().into())]);
                item.checked = s.path == now;
                m.children.push(item);
            }
            return vec![m];
        }
        // What changed is only of interest where it was.
        "toggle_inline_diff" | "revert_hunk" if m.id.ends_with("diff hunk") => {
            match app.focused_view().and_then(|v| remex_editor::cmd_diff::is_shown(app, v)) {
                None => return vec![],
                Some(true) if m.command == "toggle_inline_diff" => m.caption = "Hide Diff Hunk".to_owned(),
                _ => {}
            }
        }
        c if c.starts_with('$') => return vec![],
        _ => {}
    }
    m.children = std::mem::take(&mut m.children).into_iter().flat_map(|c| expand(app, c)).collect();
    if !m.command.is_empty() {
        m.key = app.prefs.keymap.single_key_for(&m.command, &m.args).cloned();
        m.keys = app.prefs.keymap.keys_for(&m.command, &m.args).unwrap_or_default();
        m.checked = is_checked(app, &m);
    }
    vec![m]
}

/// What to do about the misspelled word at the cursor.
fn spelling(app: &mut App) -> Vec<MenuItem> {
    let Some(v) = app.focused_view() else { return vec![] };
    let Some((_, word)) = remex_editor::spell::word_at_caret(app, v) else { return vec![] };
    let item =
        |caption: &str, command: &str, word: &str| MenuItem::new(caption, command, &[("word", word.into())]);
    let mut out: Vec<_> = (remex_editor::spell::suggestions(app, v, &word).iter().take(6))
        .map(|w| item(w, "correct_word", w))
        .collect();
    out.push(MenuItem { separator: true, ..MenuItem::default() });
    out.push(item("Add to Dictionary", "add_word", &word));
    out.push(item("Ignore Word", "ignore_word", &word));
    out
}

fn syntaxes(app: &App) -> Vec<MenuItem> {
    let now = app.focused_view().map_or(String::new(), |v| app.buffer(v).syntax().to_owned());
    let mut list: Vec<_> = app.prefs.syntaxes.syntaxes().iter().filter(|s| !s.hidden).collect();
    list.sort_by_key(|s| s.name.to_lowercase());
    let item = |s: &remex_syntax::SyntaxInfo| {
        let mut m = MenuItem::new(s.name.clone(), "set_file_type", &[("syntax", s.path.as_str().into())]);
        m.checked = s.path == now;
        m
    };
    let mut out = Vec::new();
    let found = app.active_window.and_then(|w| remex_editor::cmd_window::extension_and_syntax(app, w));
    if let Some((ext, name)) = found {
        out.push(MenuItem::new(format!("Use {name} for All .{ext} Files"), "use_syntax_for_extension", &[]));
        out.push(MenuItem { separator: true, ..MenuItem::default() });
    }
    out.extend(list.into_iter().map(item));
    out
}

fn is_checked(app: &App, m: &MenuItem) -> bool {
    let Some(w) = app.active_window.and_then(|w| app.window(w)) else { return false };
    let view = w.active_view();
    let setting = |k: &str| view.and_then(|v| app.view(v).settings.get(k).cloned());
    match m.command.as_str() {
        "toggle_side_bar" => w.side_bar_visible,
        "toggle_minimap" => w.minimap_visible,
        "toggle_status_bar" => w.status_bar_visible,
        "toggle_tabs" => w.tabs_visible,
        "toggle_record_macro" => app.macros.recording,
        "toggle_setting" => {
            let k = m.args.str("setting").unwrap_or("");
            match k {
                "word_wrap" => view.is_some_and(|v| app.view(v).wraps()),
                _ => setting(k).is_some_and(|v| v.truthy()),
            }
        }
        "set_setting" => setting(m.args.str("setting").unwrap_or("")).as_ref() == m.args.get("value"),
        "set_line_ending" => {
            let want = m.args.str("type").and_then(remex_text::LineEnding::from_name);
            view.is_some_and(|v| Some(app.buffer(v).line_ending) == want)
        }
        _ => false,
    }
}

/// Removes separators at the ends and next to each other.
fn tidy(list: &mut Vec<MenuItem>) {
    let mut last = true;
    list.retain(|m| {
        let keep = !(m.separator && last);
        if keep {
            last = m.separator;
        }
        keep
    });
    if list.last().is_some_and(|m| m.separator) {
        list.pop();
    }
    list.iter_mut().for_each(|m| tidy(&mut m.children));
}

/// Runs the command of an item. Entries of the side bar get the paths that
/// were clicked.
pub fn activate(app: &mut App, window: Option<WindowId>, m: &MenuItem) {
    let mut args = m.args.clone();
    let paths = args.get("paths").is_some_and(|p| p.items().is_empty());
    if paths && let Some(p) = window.and_then(|w| app.window(w)).and_then(|w| w.side_bar.selected.clone()) {
        let mut map: Map = args.into_object().unwrap_or_default();
        map.insert("paths", Value::Array(vec![p.to_string_lossy().as_ref().into()]));
        args = Value::Object(map);
    }
    app.run_in(window, None, &m.command, &args);
    app.redraw = true;
}
