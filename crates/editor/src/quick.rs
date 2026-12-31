//! Overlays with a filtered list: Goto Anything, the command palette and
//! lists of commands and plugins.

use crate::app::App;
use crate::files::{OpenFlags, parse_position};
use crate::fuzzy::Fuzzy;
use crate::region::{Region, Selection};
use crate::symbols::Kind;
use crate::view::ViewId;
use crate::window::WindowId;
use remex_config::{Map, Value};
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub label: String,
    pub details: String,
    /// Shown at the right, such as the keys of a command.
    pub annotation: String,
    pub kind: Kind,
}

impl Item {
    pub fn new(label: impl Into<String>) -> Item {
        Item { label: label.into(), ..Item::default() }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub item: usize,
    pub at: Vec<usize>,
}

type Pick = Box<dyn FnOnce(&mut App, usize)>;
type Watch = Rc<dyn Fn(&mut App, usize)>;
type Cancel = Box<dyn FnOnce(&mut App)>;
type Enter = Box<dyn FnOnce(&mut App, String)>;
type Change = Rc<dyn Fn(&mut App, String)>;

pub enum OverlayMode {
    /// Files, and after `@`, `#` or `:` symbols, words and lines.
    Goto {
        files: Vec<PathBuf>,
        preview: Option<ViewId>,
        /// The preview that was not there before.
        made: Option<ViewId>,
        origin: Option<(ViewId, Selection, (f32, f64))>,
    },
    Commands(Vec<(String, Value)>),
    List {
        pick: Option<Pick>,
        watch: Option<Watch>,
        cancel: Option<Cancel>,
    },
    /// Only a line of text, no list.
    Input {
        caption: String,
        enter: Option<Enter>,
        change: Option<Change>,
        cancel: Option<Cancel>,
    },
}

pub struct Overlay {
    pub input: ViewId,
    pub placeholder: String,
    pub items: Vec<Item>,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub scroll: f32,
    pub mode: OverlayMode,
    /// Items match anywhere instead of from the query's best place.
    pub keep_order: bool,
}

impl Overlay {
    pub fn kind_name(&self) -> &'static str {
        match self.mode {
            OverlayMode::Goto { .. } => "goto",
            OverlayMode::Commands(_) => "command_palette",
            OverlayMode::List { .. } => "select",
            OverlayMode::Input { .. } => "input",
        }
    }
}

fn open(app: &mut App, w: WindowId, placeholder: &str, items: Vec<Item>, mode: OverlayMode, text: &str) {
    close(app, w, true);
    let input = app.new_view(None, Some("overlay"));
    app.buffer_mut(input).scratch = true;
    app.set_text(input, text);
    let overlay = Overlay {
        input,
        placeholder: placeholder.to_owned(),
        items,
        rows: vec![],
        selected: 0,
        scroll: 0.0,
        mode,
        keep_order: false,
    };
    if let Some(window) = app.window_mut(w) {
        window.overlay = Some(overlay);
    }
    app.completions.hide();
    refilter(app, w);
    app.redraw = true;
}

pub fn show(app: &mut App, w: WindowId, placeholder: &str, items: Vec<Item>, pick: Pick) {
    show_with(app, w, placeholder, items, 0, pick, None, None);
}

#[allow(clippy::too_many_arguments)]
pub fn show_with(
    app: &mut App,
    w: WindowId,
    placeholder: &str,
    items: Vec<Item>,
    selected: usize,
    pick: Pick,
    watch: Option<Watch>,
    cancel: Option<Cancel>,
) {
    open(app, w, placeholder, items, OverlayMode::List { pick: Some(pick), watch, cancel }, "");
    if let Some(o) = app.window_mut(w).and_then(|w| w.overlay.as_mut()) {
        o.selected = selected.min(o.rows.len().saturating_sub(1));
    }
}

pub fn input(app: &mut App, w: WindowId, caption: &str, text: &str, enter: Enter, cancel: Option<Cancel>) {
    input_with(app, w, caption, text, enter, None, cancel);
}

pub fn input_with(
    app: &mut App,
    w: WindowId,
    caption: &str,
    text: &str,
    enter: Enter,
    change: Option<Change>,
    cancel: Option<Cancel>,
) {
    let mode = OverlayMode::Input { caption: caption.to_owned(), enter: Some(enter), change, cancel };
    open(app, w, caption, vec![], mode, text);
    if let Some(v) = app.window(w).and_then(|w| w.overlay.as_ref()).map(|o| o.input) {
        app.select(v, vec![Region::new(0, text.len())]);
    }
}

/// Closes the overlay. When cancelled, previews are undone.
pub fn close(app: &mut App, w: WindowId, cancelled: bool) {
    let Some(o) = app.window_mut(w).and_then(|w| w.overlay.take()) else { return };
    app.views.remove(&o.input).map(|v| app.buffers.remove(&v.buffer));
    app.redraw = true;
    if !cancelled {
        return;
    }
    match o.mode {
        OverlayMode::Goto { origin, made, .. } => {
            let is_back = origin.as_ref().is_some_and(|o| app.views.contains_key(&o.0) && Some(o.0) != made);
            restore(app, w, origin);
            if let Some(v) = made.filter(|_| is_back) {
                app.drop_preview(w, v);
            }
        }
        OverlayMode::List { cancel, .. } | OverlayMode::Input { cancel, .. } => {
            if let Some(c) = cancel {
                c(app);
            }
        }
        OverlayMode::Commands(_) => {}
    }
}

fn restore(app: &mut App, w: WindowId, origin: Option<(ViewId, Selection, (f32, f64))>) {
    if let Some((v, s, scroll)) = origin.filter(|o| app.views.contains_key(&o.0)) {
        app.set_selection(v, s);
        let view = app.view_mut(v);
        (view.scroll, view.shown_y) = (scroll, scroll.1);
        if let Some(window) = app.window_mut(w) {
            window.focus_view(v);
        }
    }
}

pub fn show_goto(app: &mut App, w: WindowId, text: &str, show_files: bool) {
    let _ = show_files;
    let origin = app.window(w).and_then(|w| w.active_view()).map(|v| {
        let view = app.view(v);
        (v, view.selection.clone(), view.scroll)
    });
    let mode = OverlayMode::Goto { files: vec![], preview: None, made: None, origin };
    open(app, w, "Goto Anything", vec![], mode, text);
}

/// The list of project files arrived while the overlay was open.
pub fn files_changed(app: &mut App, w: WindowId) {
    if app.window(w).and_then(|w| w.overlay.as_ref()).is_some_and(|o| o.kind_name() == "goto") {
        refilter(app, w);
        app.redraw = true;
    }
}

/// Splits a Goto query into a file part and what follows.
fn split_goto(text: &str) -> (&str, Option<(char, &str)>) {
    let at = text
        .char_indices()
        .find(|(i, c)| matches!(c, '@' | '#' | ':') && !(*i > 0 && *c == ':' && text[..*i].len() == 1));
    match at {
        Some((i, c)) => (&text[..i], Some((c, &text[i + 1..]))),
        None => (text, None),
    }
}

/// Text changed in the input of an overlay.
pub fn input_changed(app: &mut App, v: ViewId, modified: bool) {
    let w = app.windows.iter().find(|w| w.overlay.as_ref().is_some_and(|o| o.input == v)).map(|w| w.id);
    if let Some(w) = w.filter(|_| modified) {
        if let Some(OverlayMode::Input { change: Some(f), .. }) =
            app.window(w).and_then(|w| w.overlay.as_ref()).map(|o| &o.mode)
        {
            let f = f.clone();
            return f(app, app.text(v));
        }
        refilter(app, w);
        highlighted(app, w);
    }
}

fn relative(app: &App, w: WindowId, path: &Path) -> String {
    let folders = app.window(w).map_or(&[][..], |w| &w.side_bar.folders);
    for f in folders {
        if let Ok(rel) = path.strip_prefix(&f.path) {
            let rel = rel.to_string_lossy();
            // With several folders their names tell files apart.
            return if folders.len() > 1 { format!("{}/{rel}", f.display_name()) } else { rel.into_owned() };
        }
    }
    path.display().to_string()
}

const MAX_ROWS: usize = 2000;

fn refilter(app: &mut App, w: WindowId) {
    let Some(input) = app.window(w).and_then(|w| w.overlay.as_ref()).map(|o| o.input) else { return };
    let text = app.text(input);
    let is_goto = app.window(w).and_then(|w| w.overlay.as_ref()).is_some_and(|o| o.kind_name() == "goto");
    if is_goto {
        return refilter_goto(app, w, &text);
    }
    let Some(o) = app.window_mut(w).and_then(|w| w.overlay.as_mut()) else { return };
    let fuzzy = Fuzzy::new(&text);
    let mut rows: Vec<(i32, Row)> = (o.items.iter().enumerate())
        .filter_map(|(i, item)| {
            let found = fuzzy.find(&item.label)?;
            Some((found.score, Row { item: i, at: found.at }))
        })
        .collect();
    if !fuzzy.is_empty() {
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    }
    rows.truncate(MAX_ROWS.max(o.items.len().min(20_000)));
    o.rows = rows.into_iter().map(|r| r.1).collect();
    (o.selected, o.scroll) = (0, 0.0);
}

fn refilter_goto(app: &mut App, w: WindowId, text: &str) {
    let (file, rest) = split_goto(text);
    let mut items = Vec::new();
    let mut rows = Vec::new();
    let mut files = Vec::new();
    match rest {
        // A symbol or word of the file found so far, or of the active one.
        Some((c @ ('@' | '#'), query)) => {
            if let Some(v) = goto_target(app, w, file) {
                let mut list: Vec<Item> = if c == '@' {
                    let item = |(label, s): (String, crate::highlight::Symbol)| {
                        let kind = Kind::of_scope(&remex_syntax::scope_names(s.scope));
                        Item { label, details: String::new(), annotation: String::new(), kind }
                    };
                    app.symbols(v).into_iter().map(item).collect()
                } else {
                    buffer_words(app, v).into_iter().map(Item::new).collect()
                };
                let fuzzy = Fuzzy::new(query);
                let mut found: Vec<(i32, Row)> = (list.iter().enumerate())
                    .filter_map(|(i, it)| fuzzy.find(&it.label).map(|m| (m.score, Row { item: i, at: m.at })))
                    .collect();
                if !fuzzy.is_empty() {
                    found.sort_by_key(|r| std::cmp::Reverse(r.0));
                }
                rows = found.into_iter().map(|r| r.1).take(MAX_ROWS).collect();
                items.append(&mut list);
            }
        }
        Some(_) => {}
        None => {
            // Recently used files come first and win ties.
            let window = app.window(w).expect("checked by the caller");
            let active = window.active_view().and_then(|v| app.buffer(v).file.clone());
            let mut all: Vec<PathBuf> = (window.stack.iter().chain(window.tabs().collect::<Vec<_>>().iter()))
                .filter_map(|v| app.views.get(v).and_then(|_| app.buffer(*v).file.clone()))
                .filter(|f| Some(f) != active.as_ref())
                .collect();
            let mut seen: std::collections::HashSet<PathBuf> = all.iter().cloned().collect();
            let mut unique = Vec::new();
            for p in all.drain(..) {
                if seen.remove(&p) {
                    unique.push(p);
                }
            }
            let open: std::collections::HashSet<&PathBuf> = unique.iter().collect();
            let project = app.index.project_files.get(&w).cloned().unwrap_or_default();
            let fuzzy = Fuzzy::new(file);
            let candidates = unique.iter().chain(project.iter().filter(|p| !open.contains(p)));
            let mut found: Vec<(i32, PathBuf, String, Vec<usize>)> = Vec::new();
            for (i, p) in candidates.enumerate() {
                if fuzzy.is_empty() && found.len() >= MAX_ROWS {
                    break;
                }
                let label = relative(app, w, p);
                if let Some(m) = fuzzy.find(&label) {
                    let recent = if i < unique.len() { 4 } else { 0 };
                    found.push((m.score + recent, p.clone(), label, m.at));
                }
            }
            if !fuzzy.is_empty() {
                found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.len().cmp(&b.2.len())));
            }
            found.truncate(MAX_ROWS);
            for (i, (_, p, label, at)) in found.into_iter().enumerate() {
                files.push(p);
                items.push(Item::new(label));
                rows.push(Row { item: i, at });
            }
        }
    }
    let Some(o) = app.window_mut(w).and_then(|w| w.overlay.as_mut()) else { return };
    if let OverlayMode::Goto { files: f, .. } = &mut o.mode
        && rest.is_none()
    {
        *f = files;
    }
    (o.items, o.rows, o.selected, o.scroll) = (items, rows, 0, 0.0);
}

/// What an empty list says.
pub fn nothing_found(app: &App, w: WindowId) -> &'static str {
    let Some(window) = app.window(w) else { return "" };
    let Some(o) = &window.overlay else { return "" };
    if !matches!(o.mode, OverlayMode::Goto { .. }) {
        return "No matches";
    }
    let no_files = app.index.project_files.get(&w).is_none_or(|f| f.is_empty());
    match split_goto(&app.text(o.input)).1 {
        Some((':', _)) => "Type the number of a line",
        None if no_files => "No open file matches. Open a folder to find all files in it.",
        _ => "No matches",
    }
}

fn buffer_words(app: &App, v: ViewId) -> Vec<String> {
    let rope = &app.buffer(v).rope;
    let text = rope.text_lossless(0..rope.floor_char(rope.len().min(4 << 20)));
    let mut seen = std::collections::HashSet::new();
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| w.len() > 1 && seen.insert(*w))
        .map(str::to_owned)
        .collect()
}

/// The view a query refers to: the best match for its file part.
fn goto_target(app: &mut App, w: WindowId, file: &str) -> Option<ViewId> {
    let o = app.window(w)?.overlay.as_ref()?;
    let OverlayMode::Goto { files, preview, origin, .. } = &o.mode else { return None };
    if file.is_empty() {
        return origin.as_ref().map(|o| o.0);
    }
    if let Some(p) = preview.filter(|p| app.views.contains_key(p)) {
        return Some(p);
    }
    let path = files.get(o.selected).or(files.first())?.clone();
    show_preview(app, w, &path)
}

fn show_preview(app: &mut App, w: WindowId, path: &Path) -> Option<ViewId> {
    let big = std::fs::metadata(path).is_ok_and(|m| m.len() > 4 << 20);
    if big || app.filters(w).is_binary(path) {
        return None;
    }
    let flags = OpenFlags { transient: true, keep_focus: true, ..OpenFlags::default() };
    let is_new = app.view_of_file(path).is_none();
    let v = app.open_file(w, path, flags)?;
    if let Some(OverlayMode::Goto { preview, made, .. }) =
        app.window_mut(w)?.overlay.as_mut().map(|o| &mut o.mode)
    {
        *preview = Some(v);
        if is_new {
            *made = Some(v);
        }
    }
    Some(v)
}

pub fn select(app: &mut App, w: WindowId, by: isize) {
    if let Some(o) = app.window_mut(w).and_then(|w| w.overlay.as_mut()) {
        let n = o.rows.len() as isize;
        if n > 0 {
            o.selected = (o.selected as isize + by).rem_euclid(n) as usize;
            highlighted(app, w);
        }
    }
}

/// Shows what the selected row stands for.
fn highlighted(app: &mut App, w: WindowId) {
    let Some(o) = app.window(w).and_then(|w| w.overlay.as_ref()) else { return };
    let row = o.rows.get(o.selected).map(|r| r.item);
    let label = row.map(|i| o.items[i].label.clone());
    let text = app.text(o.input);
    let o = app.window(w).and_then(|w| w.overlay.as_ref()).expect("still open");
    match &o.mode {
        OverlayMode::List { watch: Some(watch), .. } => {
            if let Some(i) = row {
                watch.clone()(app, i);
            }
        }
        OverlayMode::Goto { files, .. } => {
            let (file, rest) = split_goto(&text);
            match rest {
                None => {
                    if let Some(path) = row.and_then(|i| files.get(i)).cloned().filter(|_| !text.is_empty())
                        && app.prefs.global().bool("preview_on_click", true)
                    {
                        show_preview(app, w, &path);
                    }
                }
                Some((c, query)) => {
                    let Some(v) = goto_target(app, w, file) else { return };
                    go_inside(app, v, c, query, row, label.as_deref());
                }
            }
        }
        _ => {}
    }
}

/// Goes to a line, symbol or word of a view.
fn go_inside(app: &mut App, v: ViewId, c: char, query: &str, row: Option<usize>, label: Option<&str>) {
    let rope = app.rope(v);
    let region = match c {
        ':' => {
            let (line, col) = query.split_once(':').unwrap_or((query, "1"));
            let Ok(line) = line.trim().parse::<usize>() else { return };
            return app.go_to(v, line, col.trim().parse().unwrap_or(1));
        }
        '@' => {
            let Some((_, s)) = row.and_then(|i| app.symbols(v).into_iter().nth(i)) else { return };
            let start = rope.line_to_byte(s.line);
            Region::new(start + s.start, start + s.end)
        }
        _ => {
            let Some(word) = label else { return };
            let found = crate::find::Finder::new(
                word,
                crate::find::FindFlags { regex: false, case: true, word: true },
            );
            let Some(r) = found.ok().and_then(|f| f.next(&rope, 0..rope.len())) else { return };
            Region::new(r.start, r.end)
        }
    };
    app.select(v, vec![region]);
    let (view, b) = app.both(v);
    view.show(&b.rope, region.begin(), true);
}

/// Enter was pressed, or a row was clicked.
pub fn accept(app: &mut App, w: WindowId, side_by_side: bool) {
    let Some(o) = app.window(w).and_then(|w| w.overlay.as_ref()) else { return };
    let text = app.text(o.input);
    let o = app.window(w).and_then(|w| w.overlay.as_ref()).expect("still open");
    let row = o.rows.get(o.selected).map(|r| r.item);
    let label = row.map(|i| o.items[i].label.clone());
    if let OverlayMode::Goto { files, .. } = &o.mode {
        let (file, rest) = split_goto(&text);
        let path = if rest.is_none() { row.and_then(|i| files.get(i)).cloned() } else { None };
        let origin = match &app.window(w).and_then(|w| w.overlay.as_ref()).expect("still open").mode {
            OverlayMode::Goto { origin, .. } => origin.clone(),
            _ => None,
        };
        // Previews may have moved the caret there.
        let leave = |app: &mut App| {
            if let Some((v, s, _)) = origin.filter(|o| app.views.contains_key(&o.0)) {
                app.add_jump_at(v, s.first().b);
            }
        };
        match rest {
            None => {
                let Some(path) = path else { return };
                leave(app);
                close(app, w, false);
                app.open_file(w, &path, OpenFlags { side_by_side, ..OpenFlags::default() });
            }
            Some((c, query)) => {
                let Some(v) = goto_target(app, w, file) else { return close(app, w, true) };
                leave(app);
                go_inside(app, v, c, query, row, label.as_deref());
                let selection = app.view(v).selection.clone();
                close(app, w, false);
                if let Some(f) = app.buffer(v).file.clone() {
                    app.open_file(w, &f, OpenFlags::default());
                } else {
                    app.activate(w, v);
                }
                app.set_selection(v, selection);
            }
        }
        return;
    }
    let Some(o) = app.window_mut(w).and_then(|w| w.overlay.as_mut()) else { return };
    match &mut o.mode {
        OverlayMode::Commands(list) => {
            let Some((name, args)) = row.map(|i| list[i].clone()) else { return };
            close(app, w, false);
            if let Some(l) = label {
                crate::cmd_find::remember(app, "commands", &l);
            }
            app.run(&name, &args);
        }
        OverlayMode::List { pick, .. } => {
            let (Some(i), Some(pick)) = (row, pick.take()) else { return };
            close(app, w, false);
            pick(app, i);
        }
        OverlayMode::Input { enter, .. } => {
            let Some(enter) = enter.take() else { return };
            close(app, w, false);
            enter(app, text);
        }
        OverlayMode::Goto { .. } => {}
    }
}

/// Only Macs have a Finder.
pub fn caption(text: &str) -> std::borrow::Cow<'_, str> {
    match text.contains("Reveal in Finder") && cfg!(not(target_os = "macos")) {
        true => text.replace("Reveal in Finder", "Open Containing Folder").into(),
        false => text.into(),
    }
}

/// Reads the captions of all `.sublime-commands` files.
pub fn show_commands(app: &mut App, w: WindowId, text: &str) {
    let mut found: Vec<(Item, (String, Value))> = Vec::new();
    for path in app.prefs.packages.with_extension("sublime-commands") {
        let Some(v) = app.prefs.packages.read_json(&path) else { continue };
        for c in v.items() {
            let (Some(caption), Some(command)) = (c.str("caption"), c.str("command")) else { continue };
            let args = c.get("args").cloned().unwrap_or_default();
            if !app.is_enabled(command, &args) {
                continue;
            }
            let mut item = Item::new(self::caption(caption));
            item.annotation = app.prefs.keymap.keys_for(command, &args).unwrap_or_default();
            if let Some(label) = app.command_label(command) {
                item.annotation = format!("{label}  {}", item.annotation).trim_end().to_owned();
            }
            found.push((item, (command.to_owned(), args)));
        }
    }
    for s in app.prefs.syntaxes.syntaxes().iter().filter(|s| !s.hidden) {
        let mut args = Map::new();
        args.insert("syntax", s.path.as_str());
        found.push((
            Item::new(format!("Set Syntax: {}", s.name)),
            ("set_file_type".into(), Value::Object(args)),
        ));
    }
    // Commands used lately come first.
    let recent = app.histories.get("commands").cloned().unwrap_or_default();
    let rank = |label: &str| recent.iter().position(|r| r == label).unwrap_or(usize::MAX);
    found.sort_by_cached_key(|f| (rank(&f.0.label), f.0.label.to_lowercase()));
    let (items, commands) = found.into_iter().unzip();
    open(app, w, "Command Palette", items, OverlayMode::Commands(commands), text);
}

/// Opens a file with an optional position, as given on a command line.
pub fn open_with_position(app: &mut App, w: WindowId, text: &str) {
    if Path::new(text).exists() {
        app.open_file(w, Path::new(text), OpenFlags::default());
        return;
    }
    let (file, at) = parse_position(text);
    app.open_file(w, Path::new(file), OpenFlags { at, ..OpenFlags::default() });
}
