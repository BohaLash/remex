//! Find and replace, in one view or in many files.

use crate::app::App;
use crate::cmd_text::Changes;
use crate::find::{FindFlags, Finder};
use crate::motion as m;
use crate::region::{Region, Selection};
use crate::sidebar::{Filters, Folder, expand_home, glob};
use crate::view::{RegionSet, ViewId, region_flags};
use crate::window::{Focus, WindowId};
use remex_config::{Map, Value};
use remex_text::Rope;
use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// More matches than this are not selected or listed.
const MAX_MATCHES: usize = 1_000_000;

fn flags(app: &App) -> FindFlags {
    let word = app.find.word || app.find.whole.as_ref() == Some(&app.find.pattern);
    FindFlags { regex: app.find.regex, case: app.find.case, word }
}

thread_local! {
    /// The last pattern; compiling is not free and happens on every frame.
    static LAST: RefCell<Option<(String, FindFlags, Rc<Result<Finder, String>>)>> = const { RefCell::new(None) };
}

fn finder(app: &App) -> Rc<Result<Finder, String>> {
    let flags = flags(app);
    LAST.with_borrow_mut(|last| match last {
        Some((p, f, r)) if *p == app.find.pattern && *f == flags => r.clone(),
        _ => {
            let r = Rc::new(Finder::new(&app.find.pattern, flags));
            *last = Some((app.find.pattern.clone(), flags, r.clone()));
            r
        }
    })
}

/// Commands that act on the view they run in.
pub fn run_text(app: &mut App, v: ViewId, name: &str, args: &Value) -> bool {
    match name {
        "find_under_expand" => under_expand(app, v, false),
        "find_under_expand_skip" => under_expand(app, v, true),
        "find_under" | "find_under_prev" | "find_all_under" => {
            if !take_pattern(app, v) {
                return true;
            }
            match name {
                "find_all_under" => find_all(app, v),
                _ => {
                    let r = app.view(v).selection.last();
                    let forward = name == "find_under";
                    find_from(app, v, if forward { r.end() } else { r.begin() }, forward);
                }
            }
        }
        "slurp_find_string" => {
            take_pattern(app, v);
            app.find.whole = None;
        }
        "slurp_replace_string" => {
            app.find.replacement = crate::cmd_text::selected_text(app, v, "\n");
            sync_widgets(app);
        }
        "clear_find_highlight" => drop(app.view_mut(v).regions.remove("find")),
        _ => {
            let _ = args;
            return false;
        }
    }
    true
}

/// Uses the text selected last as the pattern, or the word at a caret and then
/// finds only whole words.
fn take_pattern(app: &mut App, v: ViewId) -> bool {
    let rope = app.rope(v);
    let view = app.view(v);
    let r = view.selection.last();
    let range = if r.is_empty() { m::word_to_select(&rope, r.b, &view.options) } else { r.range() };
    if range.is_empty() || range.len() > MAX_PATTERN {
        return false;
    }
    let text = rope.text(range);
    let is_word = |c: Option<char>| c.is_some_and(|c| m::is_word_char(c, &view.options));
    let whole = r.is_empty() && is_word(text.chars().next()) && is_word(text.chars().last());
    set_pattern(app, text, whole);
    true
}

const MAX_PATTERN: usize = 100_000;

fn set_pattern(app: &mut App, text: String, whole: bool) {
    app.find.pattern = if app.find.regex { remex_regex::escape(&text) } else { text };
    app.find.whole = whole.then(|| app.find.pattern.clone());
    sync_widgets(app);
}

/// Shows the shared find state in the input fields of all windows.
fn sync_widgets(app: &mut App) {
    let (pattern, replacement) = (app.find.pattern.clone(), app.find.replacement.clone());
    let widgets: Vec<(ViewId, bool)> = (app.windows.iter())
        .flat_map(|w| w.widgets.iter())
        .filter_map(|(k, v)| match k.rsplit_once(':')?.1 {
            "find" => Some((*v, true)),
            "replace" => Some((*v, false)),
            _ => None,
        })
        .collect();
    for (v, find) in widgets {
        let text = if find { &pattern } else { &replacement };
        if app.text(v) != *text {
            app.set_text(v, text);
        }
    }
}

thread_local! {
    /// Selection made by `find_under_expand` from a caret: only whole words
    /// are added to it.
    static WHOLE_WORD: RefCell<Option<(ViewId, Selection)>> = const { RefCell::new(None) };
}

/// Selects the words at carets. Otherwise adds the next place with the text
/// selected last, with `skip` in place of that one.
fn under_expand(app: &mut App, v: ViewId, skip: bool) {
    let rope = app.rope(v);
    let remember = |app: &App| WHOLE_WORD.set(Some((v, app.view(v).selection.clone())));
    let before = app.view(v).selection.clone();
    if before.iter().any(Region::is_empty) {
        let o = app.view(v).options.clone();
        let word = |r: &Region| {
            let w = m::word_to_select(&rope, r.b, &o);
            if r.is_empty() { Region::new(w.start, w.end) } else { *r }
        };
        app.set_selection(v, before.map(word));
        remember(app);
        if !skip {
            return;
        }
    }
    let s = app.view(v).selection.clone();
    let whole = WHOLE_WORD.with_borrow(|w| w.as_ref().is_some_and(|w| *w == (v, s.clone())));
    // Searches on from the cursor added last, which may not be the lowest.
    let newest = app.find.reverse.then(|| s.first()).unwrap_or(s.last());
    let text = rope.text(newest.range());
    let flags = FindFlags { regex: false, case: app.find.case, word: whole };
    let Ok(f) = Finder::new(&text, flags) else { return };
    if text.len() <= MAX_PATTERN {
        set_pattern(app, text, whole);
    }
    let taken = |r: &Range<usize>| s.iter().any(|x| x.range() == *r);
    let mut found = None;
    for range in [newest.end()..rope.len(), 0..newest.begin()] {
        f.each(&rope, range, &mut |r| {
            if taken(&r) {
                return true;
            }
            found = Some(r);
            false
        });
        if found.is_some() {
            break;
        }
    }
    let mut regions = s.to_vec();
    if skip && (found.is_some() || regions.len() > 1) {
        regions.retain(|r| *r != newest);
    }
    regions.extend(found.clone().map(|r| Region::new(r.start, r.end)));
    app.select(v, regions);
    if whole {
        remember(app);
    }
    if let Some(found) = found {
        let (view, b) = app.both(v);
        view.show(&b.rope, found.start, false);
    }
}

/// Where to search: never in hidden lines.
fn scope_ranges(app: &App, v: ViewId) -> Vec<Range<usize>> {
    whole_scope(app, v).into_iter().flat_map(|r| app.view(v).shown_parts(r)).collect()
}

/// The range searches are limited to, if "in selection" is on.
fn whole_scope(app: &App, v: ViewId) -> Vec<Range<usize>> {
    let view = app.view(v);
    if app.find.in_selection {
        if let Some(s) = view.regions.get("find_scope") {
            return s.regions.iter().map(Region::range).collect();
        }
        let s: Vec<_> = view.selection.iter().filter(|r| !r.is_empty()).map(Region::range).collect();
        if !s.is_empty() {
            return s;
        }
    }
    vec![0..app.buffer(v).rope.len()]
}

pub fn find_next(app: &mut App, v: ViewId, forward: bool) -> bool {
    let s = &app.view(v).selection;
    let from = if forward { s.last().end() } else { s.first().begin() };
    find_from(app, v, from, forward)
}

fn find_from(app: &mut App, v: ViewId, from: usize, forward: bool) -> bool {
    let f = finder(app);
    let window = app.window_of(v);
    let Ok(f) = &*f else {
        if !app.find.pattern.is_empty() {
            let e = f.as_ref().as_ref().err().cloned().unwrap_or_default();
            app.status(window, &format!("Invalid pattern: {e}"));
        }
        return false;
    };
    let rope = app.rope(v);
    let scopes = scope_ranges(app, v);
    let mut wrapped = false;
    let mut found = None;
    let mut search = |range: Range<usize>| {
        if range.start <= range.end && found.is_none() {
            found = if forward { f.next(&rope, range) } else { f.prev(&rope, range) };
        }
    };
    if forward {
        scopes.iter().filter(|s| s.end >= from).for_each(|s| search(s.start.max(from)..s.end));
        // An empty match right here would be found forever.
        if found.as_ref().is_some_and(|r| r.is_empty() && r.start == from) {
            found = f.next(&rope, rope.next_char(from)..scopes.last().map_or(0, |s| s.end));
        }
    } else {
        scopes.iter().rev().filter(|s| s.start <= from).for_each(|s| search(s.start..s.end.min(from)));
    }
    if found.is_none() && app.find.wrap {
        wrapped = true;
        let mut search = |range: Range<usize>| {
            if found.is_none() {
                found = if forward { f.next(&rope, range) } else { f.prev(&rope, range) };
            }
        };
        if forward {
            scopes.iter().cloned().for_each(&mut search);
        } else {
            scopes.iter().rev().cloned().for_each(&mut search);
        }
    }
    let Some(r) = found else {
        app.status(window, &format!("Unable to find \"{}\"", app.find.pattern.clone()));
        return false;
    };
    app.select(v, vec![Region::new(r.start, r.end)]);
    let far = !app.view(v).visible_range(&rope).contains(&r.start);
    let (view, b) = app.both(v);
    view.show(&b.rope, r.start, far);
    app.status(window, if wrapped { "Wrapped around" } else { "" });
    true
}

pub fn find_all(app: &mut App, v: ViewId) {
    let f = finder(app);
    let Ok(f) = &*f else { return };
    let rope = app.rope(v);
    let found: Vec<Region> = (scope_ranges(app, v).into_iter())
        .flat_map(|s| f.all(&rope, s, MAX_MATCHES))
        .map(|r| Region::new(r.start, r.end))
        .collect();
    let window = app.window_of(v);
    let count = found.len();
    if count > 0 {
        app.select(v, found);
        if let Some(w) = window {
            app.focus_tabs(w);
        }
    }
    app.status(window, &format!("{count} match{}", if count == 1 { "" } else { "es" }));
}

fn replace_next(app: &mut App, v: ViewId) {
    let f = finder(app);
    let Ok(f) = &*f else { return };
    let rope = app.rope(v);
    let r = app.view(v).selection.first().range();
    // Replace only what the pattern matches exactly here.
    if f.next(&rope, r.start..rope.len()) == Some(r.clone()) && !app.buffer(v).read_only {
        let text = f.replacement(&rope, &r, &app.find.replacement.clone(), app.find.preserve_case);
        let end = r.start + text.len();
        app.edit(v, &[(r, text.into_bytes())]);
        app.select(v, vec![Region::caret(end)]);
    }
    find_next(app, v, true);
}

pub fn replace_all(app: &mut App, v: ViewId) -> usize {
    let f = finder(app);
    let Ok(f) = &*f else { return 0 };
    let rope = app.rope(v);
    let with = app.find.replacement.clone();
    let mut changes: Changes = Vec::new();
    for s in scope_ranges(app, v) {
        for r in f.all(&rope, s, MAX_MATCHES) {
            let text = f.replacement(&rope, &r, &with, app.find.preserve_case);
            if changes.last().is_none_or(|c| c.0.end <= r.start) {
                changes.push((r, text.into_bytes()));
            }
        }
    }
    let selection = app.view(v).selection.clone();
    app.buffer_mut(v).begin("replace_all", &Value::Null, &selection);
    app.edit(v, &changes);
    let selection = app.view(v).selection.clone();
    app.buffer_mut(v).end(&selection);
    changes.len()
}

/// Matches to highlight in the visible part of a view.
pub fn visible_matches(app: &App, w: WindowId, v: ViewId) -> Vec<Range<usize>> {
    let Some(window) = app.window(w) else { return vec![] };
    let open =
        matches!(window.panel.as_deref(), Some("find" | "replace" | "incremental_find" | "find_in_files"));
    if !open || !app.find.highlight || app.find.pattern.is_empty() {
        return vec![];
    }
    let f = finder(app);
    let Ok(f) = &*f else { return vec![] };
    let b = app.buffer(v);
    let visible = app.view(v).visible_range(&b.rope);
    // Matches may begin above the first visible line.
    let start = b.rope.line_start(visible.start.saturating_sub(1000));
    let parts = app.view(v).shown_parts(start..visible.end);
    parts.into_iter().flat_map(|p| f.all(&b.rope, p.start..p.end.min(p.start + (4 << 20)), 5000)).collect()
}

/// Follows typing in the inputs of the find panels.
pub fn input_changed(app: &mut App, v: ViewId, modified: bool) {
    let Some(element) = app.view(v).element.clone().filter(|_| modified) else { return };
    let Some((panel, field)) = element.split_once(':') else { return };
    let Some(w) = app.window_of(v) else { return };
    match field {
        "find" => {
            app.find.pattern = app.text(v);
            app.find.whole = None;
            let Some(target) = app.window(w).and_then(|w| w.active_view()) else { return };
            if panel == "find_in_files" || app.find.pattern.is_empty() {
                return;
            }
            // Search as you type starts where the panel was opened.
            let anchor = app.view(target).regions.get("find_anchor").map(|s| s.regions[0].b);
            let at = anchor.unwrap_or_else(|| app.view(target).selection.first().begin());
            let finds = app.view(target).settings.bool("find_as_you_type", true);
            if finds && app.buffer(target).huge.is_none() {
                find_from(app, target, at, true);
            }
        }
        "replace" => app.find.replacement = app.text(v),
        _ => {}
    }
}

/// Remembers where a search starts, and what it is limited to.
fn begin_search(app: &mut App, v: ViewId) {
    let s = app.view(v).selection.clone();
    let hidden = |regions| RegionSet { regions, flags: region_flags::HIDDEN, ..RegionSet::default() };
    let view = app.view_mut(v);
    view.regions.insert("find_anchor".into(), hidden(vec![Region::caret(s.first().begin())]));
    let rope = app.rope(v);
    let multi_line = s.iter().any(|r| rope.byte_to_line(r.begin()) != rope.byte_to_line(r.end()));
    let auto = app.view(v).settings.get("auto_find_in_selection").is_some_and(Value::truthy);
    if multi_line {
        app.view_mut(v).regions.insert("find_scope".into(), hidden(s.to_vec()));
        if auto {
            app.find.in_selection = true;
        }
    } else {
        app.view_mut(v).regions.remove("find_scope");
        if auto {
            app.find.in_selection = false;
        }
        let seeds = app.view(v).settings.bool("find_selected_text", true);
        if seeds && !s.first().is_empty() && s.first().len() < 10_000 {
            take_pattern(app, v);
        }
    }
}

pub fn show_panel(app: &mut App, w: WindowId, panel: &str, args: &Value) {
    let target = app.window(w).and_then(|w| w.active_view());
    let focused_in_panel = app.window(w).is_some_and(|w| w.focus == Focus::Panel);
    app.find.reverse = args.bool("reverse").unwrap_or(false);
    for (key, field) in [
        ("regex", 0),
        ("case_sensitive", 1),
        ("whole_word", 2),
        ("in_selection", 3),
        ("wrap", 4),
        ("highlight", 5),
        ("preserve_case", 6),
    ] {
        if let Some(on) = args.bool(key) {
            let f = &mut app.find;
            *[
                &mut f.regex,
                &mut f.case,
                &mut f.word,
                &mut f.in_selection,
                &mut f.wrap,
                &mut f.highlight,
                &mut f.preserve_case,
            ][field] = on;
        }
    }
    if let Some(v) = target.filter(|_| !focused_in_panel) {
        begin_search(app, v);
    }
    for (key, field) in [("pattern", "find"), ("replace_pattern", "replace"), ("where", "where")] {
        if let Some(text) = args.str(key) {
            let v = app.widget(w, &format!("{panel}:{field}"));
            app.set_text(v, text);
            match field {
                "find" => (app.find.pattern, app.find.whole) = (text.to_owned(), None),
                "replace" => app.find.replacement = text.to_owned(),
                _ => {}
            }
        }
    }
    let fields: &[&str] = match panel {
        "replace" => &["find", "replace"],
        "find_in_files" => &["find", "where", "replace"],
        _ => &["find"],
    };
    for f in fields {
        let v = app.widget(w, &format!("{panel}:{f}"));
        app.view_mut(v).size.1 = app.view(v).line_height();
    }
    sync_widgets(app);
    let input = app.widget(w, &format!("{panel}:find"));
    let len = app.buffer(input).rope.len();
    app.select(input, vec![Region::new(0, len)]);
    if let Some(window) = app.window_mut(w) {
        window.panel = Some(panel.to_owned());
        window.panel_input = format!("{panel}:find");
        window.focus = Focus::Panel;
        window.overlay = None;
    }
}

pub fn remember(app: &mut App, name: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let h = app.histories.entry(name.to_owned()).or_default();
    h.retain(|t| t != text);
    h.insert(0, text.to_owned());
    h.truncate(50);
}

/// Commands of the find panels, run on the active tab.
pub fn run_window(app: &mut App, w: WindowId, name: &str, args: &Value) -> bool {
    let Some(v) = app.window(w).and_then(|w| w.active_view()) else {
        return match name {
            "find_all" => {
                find_in_files(app, w);
                true
            }
            _ => false,
        };
    };
    let panel = app.window(w).and_then(|w| w.panel.clone()).unwrap_or_default();
    let close = args.bool("close_panel").unwrap_or(false);
    remember(app, "find", &app.find.pattern.clone());
    match name {
        "find_next" | "find_prev" => {
            let forward = (name == "find_next") != app.find.reverse;
            find_next(app, v, forward);
        }
        "find_all" if panel == "find_in_files" => find_in_files(app, w),
        "find_all" => find_all(app, v),
        "replace_next" => {
            let args = Value::Object(Map::new());
            let before = app.view(v).selection.clone();
            app.buffer_mut(v).begin("replace_next", &args, &before);
            replace_next(app, v);
            let after = app.view(v).selection.clone();
            app.buffer_mut(v).end(&after);
        }
        "replace_all" => {
            remember(app, "replace", &app.find.replacement.clone());
            if panel == "find_in_files" {
                replace_in_files(app, w);
                return true;
            }
            let n = replace_all(app, v);
            app.status(Some(w), &format!("Replaced {n} occurrence{}", if n == 1 { "" } else { "s" }));
        }
        "toggle_regex" => app.find.regex ^= true,
        "toggle_case_sensitive" => app.find.case ^= true,
        "toggle_whole_word" => app.find.word ^= true,
        "toggle_wrap" => app.find.wrap ^= true,
        "toggle_in_selection" => app.find.in_selection ^= true,
        "toggle_highlight" => app.find.highlight ^= true,
        "toggle_preserve_case" => app.find.preserve_case ^= true,
        _ => return false,
    }
    if close {
        crate::cmd_window::hide_panel(app, w, false);
    }
    true
}

// Find in files

/// What the "where" field describes.
#[derive(Debug, Default, PartialEq)]
struct Where {
    folders: Vec<Folder>,
    files: Vec<PathBuf>,
    include: Vec<String>,
    exclude: Vec<String>,
}

fn parse_where(app: &App, w: WindowId, text: &str) -> Where {
    let mut out = Where::default();
    let Some(window) = app.window(w) else { return out };
    let open_files = || window.tabs().filter_map(|v| app.buffer(v).file.clone()).collect::<Vec<_>>();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (negated, body) = part.strip_prefix('-').map_or((false, part), |p| (true, p));
        match body {
            "<open folders>" | "<project filters>" | "<open folders and files>" => {
                out.folders.extend(window.side_bar.folders.iter().cloned())
            }
            "<open files>" => out.files.extend(open_files()),
            "<current file>" => {
                out.files.extend(window.active_view().and_then(|v| app.buffer(v).file.clone()))
            }
            _ if negated => out.exclude.push(body.to_owned()),
            _ if body.starts_with(['/', '~']) && !body.contains('*') => {
                let path = expand_home(body);
                if path.is_dir() { out.folders.push(Folder::new(path)) } else { out.files.push(path) }
            }
            _ => out.include.push(body.to_owned()),
        }
    }
    if out.folders.is_empty() && out.files.is_empty() {
        out.folders.extend(window.side_bar.folders.iter().cloned());
        if out.folders.is_empty() {
            out.files = open_files();
        }
    }
    out.folders.dedup_by(|a, b| a.path == b.path);
    out
}

impl Where {
    fn takes(&self, path: &std::path::Path) -> bool {
        let (name, full) = (path.file_name().unwrap_or_default().to_string_lossy(), path.to_string_lossy());
        let hit = |p: &String| {
            let p = p.trim_end_matches('/');
            glob(p, &name)
                || glob(&format!("*/{}", p.trim_start_matches('/')), &full)
                || glob(&format!("*/{}/*", p.trim_start_matches('/')), &full)
        };
        (self.include.is_empty() || self.include.iter().any(hit)) && !self.exclude.iter().any(hit)
    }

    /// All files, in order.
    fn list(&self, filters: &Filters, gitignore: bool, cancel: &AtomicBool) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.files.iter().filter(|p| self.takes(p)).cloned().collect();
        crate::walk::walk(&self.folders, filters, gitignore, &mut |p| {
            if !filters.is_binary(&p) && self.takes(&p) {
                out.push(p);
            }
            !cancel.load(Ordering::Relaxed)
        });
        out
    }
}

struct FileMatches {
    path: PathBuf,
    /// Line number, text, and matches as byte ranges in it.
    lines: Vec<(usize, String, Vec<Range<usize>>)>,
    count: usize,
}

const MAX_SHOWN_LINE: usize = 2000;

fn search_file(
    f: &Finder,
    path: &std::path::Path,
    open: Option<&Rope>,
    context: usize,
) -> Option<FileMatches> {
    let rope = match open {
        Some(r) => r.clone(),
        None => {
            let meta = std::fs::metadata(path).ok()?;
            if meta.len() > 256 << 20 || !meta.is_file() {
                return None;
            }
            let bytes = std::fs::read(path).ok()?;
            if memchr::memchr(0, &bytes[..bytes.len().min(8192)]).is_some() {
                return None;
            }
            Rope::from_vec(bytes)
        }
    };
    let found = f.all(&rope, 0..rope.len(), 100_000);
    if found.is_empty() {
        return None;
    }
    let mut lines: Vec<(usize, String, Vec<Range<usize>>)> = Vec::new();
    let text = |line: usize| {
        let r = rope.line_range(line);
        rope.text(r.start..rope.floor_char(r.end.min(r.start + MAX_SHOWN_LINE)))
            .trim_end_matches('\r')
            .to_owned()
    };
    for r in &found {
        let line = rope.byte_to_line(r.start);
        let start = rope.line_to_byte(line);
        for l in line.saturating_sub(context)..=(line + context).min(rope.line_count() - 1) {
            if lines.last().is_none_or(|x| x.0 < l) {
                lines.push((l, text(l), vec![]));
            }
        }
        if let Some(l) = lines.iter_mut().rev().find(|l| l.0 == line) {
            let len = l.1.len();
            l.2.push((r.start - start).min(len)..(r.end - start).min(len));
        }
    }
    Some(FileMatches { path: path.to_owned(), lines, count: found.len() })
}

fn results_view(app: &mut App, w: WindowId) -> ViewId {
    let syntax = "Packages/Default/Find Results.sublime-syntax";
    // The output of a build also has results, but is no tab.
    let shown = app.window(w).and_then(|x| x.tabs().find(|v| app.buffer(*v).syntax() == syntax));
    if let Some(v) = shown {
        if let Some(window) = app.window_mut(w) {
            window.results_view = Some(v);
        }
        app.activate(w, v);
        return v;
    }
    let v = app.new_view(Some(syntax), None);
    let b = app.buffer_mut(v);
    (b.name, b.scratch) = ("Find Results".into(), true);
    app.add_tab(w, v, Default::default());
    if let Some(window) = app.window_mut(w) {
        window.results_view = Some(v);
    }
    v
}

fn find_in_files(app: &mut App, w: WindowId) {
    let pattern = app.widget_text(w, "find_in_files:find");
    let place = app.widget_text(w, "find_in_files:where");
    app.find.pattern.clone_from(&pattern);
    remember(app, "find", &pattern);
    remember(app, "where", &place);
    let f = match Finder::new(&pattern, flags(app)) {
        Ok(f) => f,
        Err(e) => return app.status(Some(w), &format!("Invalid pattern: {e}")),
    };
    let place = parse_where(app, w, &place);
    let filters = app.filters(w);
    // Unsaved text counts, not what is on disk.
    let open: std::collections::HashMap<PathBuf, Rope> = app
        .buffers
        .values()
        .filter(|b| b.is_dirty())
        .filter_map(|b| Some((b.file.clone()?, b.rope.clone())))
        .collect();
    let prefs = app.prefs.global();
    let context = prefs.int("find_in_files_context_lines", 2).clamp(0, 20) as usize;
    let gitignore = prefs.bool("find_in_files_use_gitignore", true);
    let v = results_view(app, w);
    crate::cmd_window::hide_panel(app, w, false);
    if let Some(old) = app.build.search.replace(Arc::default()) {
        old.store(true, Ordering::Relaxed);
    }
    let cancel = app.build.search.clone().expect("set above");
    let handle = app.handle();
    app.status(Some(w), "Searching…");
    std::thread::spawn(move || {
        let files = place.list(&filters, gitignore, &cancel);
        let kind = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let head = format!("Searching {} for \"{pattern}\"\n", kind(files.len(), "file", "files"));
        let add = move |text: String, found: Vec<Range<usize>>| {
            handle.post(move |app| append_results(app, v, &text, found));
        };
        add(head, vec![]);
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 8));
        let next = AtomicUsize::new(0);
        let results = std::sync::Mutex::new(std::collections::BTreeMap::new());
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        if let Some(m) = search_file(&f, path, open.get(path), context) {
                            results.lock().unwrap().insert(m.path.clone(), m);
                        }
                    }
                });
            }
        });
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let results = results.into_inner().unwrap();
        let (mut text, mut marks, mut total) = (String::new(), Vec::new(), 0);
        for m in results.values() {
            total += m.count;
            text.push_str(&format!("\n{}:\n", m.path.display()));
            let width = m.lines.last().map_or(1, |l| (l.0 + 1).to_string().len()).max(4);
            let mut last = None;
            for (n, line, found) in &m.lines {
                if last.is_some_and(|l: usize| l + 1 < *n) {
                    text.push_str(&format!("  {}\n", ".".repeat(width)));
                }
                let mark = if found.is_empty() { ' ' } else { ':' };
                text.push_str(&format!(" {:>width$}{mark} ", n + 1, width = width + 1));
                marks.extend(found.iter().map(|r| text.len() + r.start..text.len() + r.end));
                text.push_str(line);
                text.push('\n');
                last = Some(*n);
            }
        }
        text.push_str(&match total {
            0 => "\n0 matches\n".to_owned(),
            n => {
                format!("\n{} across {}\n", kind(n, "match", "matches"), kind(results.len(), "file", "files"))
            }
        });
        add(text, marks);
    });
}

fn append_results(app: &mut App, v: ViewId, text: &str, found: Vec<Range<usize>>) {
    if !app.views.contains_key(&v) {
        return;
    }
    let start = app.buffer(v).rope.len();
    let text = if start > 0 && found.is_empty() { format!("\n{text}") } else { text.to_owned() };
    app.edit(v, &[(start..start, text.clone().into_bytes())]);
    let marks = found.into_iter().map(|r| Region::new(start + r.start, start + r.end));
    let set = app.view_mut(v).regions.entry("matches".into()).or_default();
    set.regions.extend(marks);
    set.scope = "region.yellowish".into();
    set.flags = region_flags::DRAW_NO_FILL;
    if set.regions.is_empty() || text.starts_with("\nSearching") || start == 0 {
        app.select(v, vec![Region::caret(start)]);
        let (view, b) = app.both(v);
        view.show(&b.rope, b.rope.len(), false);
        view.scroll.1 = view.row_top(view.first_row(b.rope.byte_to_line(start + 1)));
        view.clamp_scroll();
    }
    let window = app.window_of(v);
    app.status(window, text.trim_end().rsplit('\n').next().unwrap_or(""));
}

fn replace_in_files(app: &mut App, w: WindowId) {
    let place = app.widget_text(w, "find_in_files:where");
    let place = parse_where(app, w, &place);
    let filters = app.filters(w);
    app.find.replacement = app.widget_text(w, "find_in_files:replace");
    let Ok(f) = Finder::new(&app.find.pattern, flags(app)) else { return };
    let gitignore = app.prefs.global().bool("find_in_files_use_gitignore", true);
    let files = place.list(&filters, gitignore, &AtomicBool::new(false));
    let hits: Vec<PathBuf> = files.into_iter().filter(|p| search_file(&f, p, None, 0).is_some()).collect();
    if hits.is_empty() {
        return app.status(Some(w), "0 matches");
    }
    let text = format!(
        "Replace all matches in {} file{}? The files are opened and not saved yet.",
        hits.len(),
        if hits.len() == 1 { "" } else { "s" }
    );
    let done = move |app: &mut App, choice: usize| {
        if choice != 0 || app.window(w).is_none() {
            return;
        }
        let in_selection = std::mem::take(&mut app.find.in_selection);
        let (mut total, count) = (0, hits.len());
        for path in hits {
            if let Some(v) = app.open_file(w, &path, Default::default()) {
                total += replace_all(app, v);
            }
        }
        app.find.in_selection = in_selection;
        let s = |n| if n == 1 { "" } else { "s" };
        let text = format!("Replaced {total} occurrence{} in {count} file{}", s(total), s(count));
        app.status(Some(w), &text);
    };
    app.effects.push(crate::app::Effect::Ask(text, vec!["Replace".into(), "Cancel".into()], Box::new(done)));
}
