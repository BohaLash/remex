//! Opening, saving and closing files.

use crate::app::{App, Effect, FileDialog};
use crate::buffer::{BufferId, Huge, Saved, Saving};
use crate::plugin::{Event, HeldSave};
use crate::region::{Region, Selection};
use crate::sidebar::{Filters, Folder};
use crate::view::ViewId;
use crate::window::{BLANK, WindowId};
use remex_config::{Map, Value};
use remex_text::source::Stamp;
use remex_text::{Encoding, FileSource, LineEnding, Rope, encoding, save, search};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// Files from this size on stay on disk while they are edited.
const HUGE: u64 = 128 << 20;
/// Files up to this size are read without a detour through another thread.
const QUICK: u64 = 8 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OpenFlags {
    /// Show as a preview tab.
    pub transient: bool,
    /// Leave the focus where it is.
    pub keep_focus: bool,
    /// Open a second view even if the file is shown already.
    pub new_view: bool,
    /// Line and column to go to, both starting at 1.
    pub at: Option<(usize, usize)>,
    pub side_by_side: bool,
    /// Add a tab at the end without showing it, unless it is the first one.
    pub background: bool,
}

/// Splits `file:12:3` into its parts.
pub fn parse_position(text: &str) -> (&str, Option<(usize, usize)>) {
    let mut parts = text.rsplitn(3, ':');
    let (last, middle, first) = (parts.next(), parts.next(), parts.next());
    let num = |s: Option<&str>| s.and_then(|s| s.parse::<usize>().ok());
    match (num(last), num(middle), first) {
        (Some(col), Some(line), Some(f)) if !f.is_empty() => (f, Some((line, col))),
        (Some(line), _, _) if middle.is_some_and(|m| !m.is_empty()) => {
            (&text[..text.rfind(':').unwrap_or(text.len())], Some((line, 1)))
        }
        _ => (text, None),
    }
}

struct Loaded {
    rope: Rope,
    encoding: Encoding,
    ending: Option<LineEnding>,
    stamp: Option<Stamp>,
    huge: Option<Arc<FileSource>>,
}

/// Pipes and devices may have no end, or wait forever.
fn check_kind(meta: &std::fs::Metadata) -> std::io::Result<()> {
    match meta.is_file() {
        true => Ok(()),
        false if meta.is_dir() => Err(std::io::Error::other("it is a folder")),
        false => Err(std::io::Error::other("it is a pipe or device")),
    }
}

/// Why a file cannot be opened. One that does not exist is a new one.
fn why_not(path: &Path) -> Option<std::io::Error> {
    let open = std::fs::metadata(path).and_then(|m| check_kind(&m)).and_then(|()| File::open(path));
    open.err().filter(|e| e.kind() != std::io::ErrorKind::NotFound)
}

fn load(path: &Path, fallback: Encoding, force: Option<Encoding>, huge_from: u64) -> std::io::Result<Loaded> {
    let meta = std::fs::metadata(path)?;
    check_kind(&meta)?;
    let stamp = Some(Stamp::of(&meta));
    if meta.len() >= huge_from && force.is_none() {
        let source = FileSource::open(path)?;
        let mut head = vec![0; source.len().min(64 * 1024)];
        source.read_uncached(0, &mut head);
        let ending = LineEnding::detect(&head);
        let rope = Rope::from_file(source.clone());
        return Ok(Loaded { rope, encoding: Encoding::Utf8, ending, stamp, huge: Some(source) });
    }
    let bytes = std::fs::read(path)?;
    let encoding = force.unwrap_or_else(|| Encoding::detect(&bytes, fallback));
    let (rope, ending) = rope_of(bytes, encoding);
    Ok(Loaded { rope, encoding, ending, stamp, huge: None })
}

/// The text of a file, and the line endings that it has there.
pub(crate) fn rope_of(bytes: Vec<u8>, encoding: Encoding) -> (Rope, Option<LineEnding>) {
    let text = encoding.decode(bytes);
    let ending = LineEnding::detect(&text);
    let text = if ending == Some(LineEnding::Unix) && memchr::memchr(b'\r', &text).is_none() {
        text
    } else {
        encoding::normalize_newlines(text)
    };
    (Rope::from_vec(text), ending)
}

/// Puts a path first in a list of recent ones.
pub(crate) fn remember(list: &mut Vec<PathBuf>, path: &Path, most: usize) {
    list.retain(|p| p != path);
    list.insert(0, path.to_owned());
    list.truncate(most);
}

impl App {
    /// Opens a file or activates the tab it is shown in.
    pub fn open_file(&mut self, window: WindowId, path: &Path, flags: OpenFlags) -> Option<ViewId> {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        let any = self.view_of_file(&path);
        let here = |v: &ViewId| self.window_of(*v) == Some(window);
        let existing = any.and_then(|v| self.views_of(self.view(v).buffer).into_iter().find(here)).or(any);
        let view = match existing {
            Some(v) if flags.background => return Some(v),
            Some(v) if !flags.new_view => {
                if self.window_of(v) != Some(window) && self.window_of(v).is_some() {
                    let buffer = self.view(v).buffer;
                    let v = self.view_for(buffer, None);
                    self.add_tab(window, v, flags);
                    v
                } else {
                    self.promote(window, v, flags);
                    v
                }
            }
            Some(v) => {
                let v = self.view_for(self.view(v).buffer, None);
                self.add_tab(window, v, flags);
                v
            }
            None => {
                if let Some(e) = why_not(&path) {
                    let text = format!("Unable to open {}: {e}", path.display());
                    match flags.transient || flags.background {
                        true => self.status(Some(window), &text),
                        false => self.effects.push(Effect::Ask(text, vec!["OK".into()], Box::new(|_, _| {}))),
                    }
                    return None;
                }
                let v = self.new_view(None, None);
                self.buffer_mut(v).file = Some(path.clone());
                self.add_tab(window, v, flags);
                self.load_file(v, None);
                if !flags.transient && !flags.background {
                    self.remember_file(&path);
                }
                v
            }
        };
        if let Some((line, col)) = flags.at {
            self.go_to(view, line, col);
        }
        self.redraw = true;
        Some(view)
    }

    /// Closes a preview that nobody wanted to keep.
    pub(crate) fn drop_preview(&mut self, window: WindowId, view: ViewId) {
        let Some(w) = self.window_mut(window) else { return };
        let Some(g) = w.groups.iter_mut().find(|g| g.transient == Some(view)) else { return };
        g.transient = None;
        w.stack.retain(|v| *v != view);
        self.drop_view(view);
    }

    /// Shows a tab that exists already; a preview may become a real tab.
    fn promote(&mut self, window: WindowId, view: ViewId, flags: OpenFlags) {
        let Some(w) = self.window_mut(window) else { return };
        if let Some(g) = w.groups.iter_mut().find(|g| g.transient == Some(view))
            && !flags.transient
        {
            g.transient = None;
            g.tabs.push(view);
        }
        if flags.keep_focus {
            if let Some(i) = w.group_of(view) {
                w.groups[i].active = Some(view);
                w.groups[i].selected = vec![view];
            }
        } else {
            self.activate(window, view);
        }
    }

    pub fn add_tab(&mut self, window: WindowId, view: ViewId, flags: OpenFlags) {
        let mut replaced = None;
        let was = self.window(window).and_then(|w| w.active_view());
        let Some(w) = self.window_mut(window) else { return };
        w.used = true;
        let blank = w.widgets.remove(BLANK).filter(|b| *b != view);
        let g = w.active_group;
        let group = &mut w.groups[g];
        if flags.background && group.active.is_some() {
            group.tabs.push(view);
            return self.refresh_settings(view);
        }
        if flags.transient {
            replaced = group.transient.replace(view);
        } else {
            let at = group
                .active
                .and_then(|a| group.tabs.iter().position(|v| *v == a))
                .map_or(group.tabs.len(), |i| i + 1);
            group.tabs.insert(at, view);
        }
        let before = group.active;
        group.active = Some(view);
        if flags.side_by_side && before.is_some_and(|b| group.selected.contains(&b)) && !flags.transient {
            group.selected.push(view);
        } else {
            group.selected = vec![view];
        }
        if let Some(old) = replaced {
            w.stack.retain(|v| *v != old);
            self.drop_view(old);
        }
        if let Some(blank) = blank {
            self.emit(Event::PreClose(blank));
            self.drop_view(blank);
        }
        self.refresh_settings(view);
        if !flags.keep_focus {
            self.activate_after(window, was, view);
        }
    }

    /// The hidden view of a window that never had a tab.
    pub fn blank_view(&mut self, window: WindowId) -> Option<ViewId> {
        let w = self.window(window).filter(|w| !w.used)?;
        if let Some(v) = w.widgets.get(BLANK) {
            return Some(*v);
        }
        let v = self.new_view(None, None);
        self.window_mut(window)?.widgets.insert(BLANK.to_owned(), v);
        Some(v)
    }

    /// Moves the focus to a tab.
    pub fn activate(&mut self, window: WindowId, view: ViewId) {
        let before = self.window(window).and_then(|w| w.active_view());
        self.activate_after(window, before, view);
    }

    fn activate_after(&mut self, window: WindowId, before: Option<ViewId>, view: ViewId) {
        if let Some(w) = self.window_mut(window) {
            w.focus_view(view);
        }
        if before != Some(view) {
            if let Some(b) = before.filter(|b| self.views.contains_key(b)) {
                self.emit(Event::Deactivated(b));
            }
            self.emit(Event::Activated(view));
            self.check_file(view);
        }
        self.redraw = true;
    }

    /// Moves a tab to a place in a group, which may be in another window.
    pub fn move_tab(&mut self, view: ViewId, to: WindowId, group: usize, index: usize) {
        let from = self.window_of(view);
        if self.window(to).is_none_or(|w| w.groups.len() <= group) {
            return;
        }
        let before = self.window(to).and_then(|w| w.active_view());
        if let Some(w) = from.and_then(|w| self.window_mut(w)) {
            w.remove_view(view, true);
        }
        let g = &mut self.window_mut(to).expect("checked above").groups[group];
        g.tabs.insert(index.min(g.tabs.len()), view);
        g.selected = vec![view];
        self.activate_after(to, before, view);
        if from != Some(to) {
            // Projects have settings of their own.
            self.refresh_settings(view);
        }
    }

    /// Gives a tab a window of its own.
    pub fn move_tab_to_new_window(&mut self, view: ViewId, frame: Option<[f64; 4]>) -> WindowId {
        let id = self.new_window();
        self.window_mut(id).expect("just added").frame = frame;
        self.move_tab(view, id, 0, 0);
        id
    }

    pub fn new_file(&mut self, window: WindowId) -> ViewId {
        let v = self.new_view(None, None);
        self.add_tab(window, v, OpenFlags::default());
        self.emit(Event::New(v));
        v
    }

    fn remember_file(&mut self, path: &Path) {
        remember(&mut self.recent_files, path, 50);
        self.effects.push(Effect::MenuChanged);
    }

    fn setting_encoding(&self, view: ViewId, key: &str) -> Option<Encoding> {
        self.view(view).settings.str(key).and_then(Encoding::from_name)
    }

    /// Reads the file of a view, in the background if it is large.
    pub fn load_file(&mut self, view: ViewId, force: Option<Encoding>) {
        let Some(path) = self.buffer(view).file.clone() else { return };
        let fallback = self.setting_encoding(view, "fallback_encoding").unwrap_or(Encoding::Windows1252);
        let huge_from = self.view(view).settings.int("huge_file_size", HUGE as i64).max(1 << 20) as u64;
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        if size > QUICK && size < huge_from {
            let handle = self.handle();
            let b = self.buffer_mut(view);
            (b.read_only, b.loading) = (true, true);
            std::thread::spawn(move || {
                let result = load(&path, fallback, force, huge_from);
                handle.post(move |app| {
                    if app.views.contains_key(&view) {
                        let b = app.buffer_mut(view);
                        (b.read_only, b.loading) = (false, false);
                        app.loaded(view, result);
                    }
                });
            });
            return;
        }
        let result = load(&path, fallback, force, huge_from);
        self.loaded(view, result);
    }

    fn loaded(&mut self, view: ViewId, result: std::io::Result<Loaded>) {
        let window = self.window_of(view);
        let loaded = match result {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // A new file: it is created when saved.
                self.detect_syntax(view);
                self.buffer_mut(view).is_new = true;
                return;
            }
            Err(e) => {
                let name = self.buffer(view).display_name();
                self.status(window, &format!("Unable to open {name}: {e}"));
                return;
            }
        };
        let default_ending = self.default_ending(view);
        let b = self.buffer_mut(view);
        b.encoding = loaded.encoding;
        b.line_ending = loaded.ending.unwrap_or(default_ending);
        b.stamp = loaded.stamp;
        b.huge = loaded.huge.map(|source| Huge {
            source,
            index: HashMap::new(),
            cancel: Arc::default(),
            wanted: None,
        });
        b.load(loaded.rope);
        let text = b.huge.is_none().then(|| b.rope.clone());
        b.set_reference(|r| r.file = text);
        b.git.forget();
        let (id, is_huge) = (b.id, b.huge.is_some());
        // Before the layout: only prose wraps, which takes longer.
        self.detect_syntax(view);
        for v in self.views_of(id) {
            let (v, b) = self.both(v);
            v.relayout(&b.rope, None);
            // Positions beyond the end move back into the text.
            let inside = |at: usize| b.rope.floor_char(at.min(b.rope.len()));
            v.selection = v.selection.map(|r| Region::new(inside(r.a), inside(r.b)));
        }
        if is_huge {
            self.index_huge(view);
            let mut m = (*self.buffer(view).settings).clone();
            m.insert("word_wrap", false);
            self.buffer_mut(view).settings = Arc::new(m);
            self.refresh_settings(view);
        }
        self.detect_indentation(view, false);
        self.check_git(view);
        self.emit(Event::Load(view));
        self.redraw = true;
    }

    fn default_ending(&self, view: ViewId) -> LineEnding {
        let name = self.view(view).settings.str("default_line_ending").unwrap_or("system");
        LineEnding::from_name(name).unwrap_or(LineEnding::Unix)
    }

    /// Counts lines of a file that stays on disk, on other threads.
    fn index_huge(&mut self, view: ViewId) {
        let handle = self.handle();
        let b = self.buffer(view);
        let (id, Some(h)) = (b.id, &b.huge) else { return };
        let (source, cancel): (Arc<FileSource>, Arc<AtomicBool>) = (h.source.clone(), h.cancel.clone());
        std::thread::spawn(move || {
            // Collect for a while so that the display is not updated too often.
            let pending = std::sync::Mutex::new((HashMap::new(), std::time::Instant::now()));
            let post = |batch: HashMap<usize, remex_text::Metrics>| {
                handle.post(move |app| app.indexed(id, batch));
            };
            search::index_file(&source, &cancel, &|batch| {
                let mut p = pending.lock().unwrap();
                p.0.extend(batch);
                if p.1.elapsed().as_millis() > 150 {
                    p.1 = std::time::Instant::now();
                    post(std::mem::take(&mut p.0));
                }
            });
            post(pending.into_inner().unwrap().0);
        });
    }

    fn indexed(&mut self, id: crate::buffer::BufferId, batch: HashMap<usize, remex_text::Metrics>) {
        let views = self.views_of(id);
        let Some(b) = self.buffers.get_mut(&id) else { return };
        let tops: Vec<usize> = views.iter().map(|v| self.views[v].top_byte(&b.rope)).collect();
        let Some(h) = &mut b.huge else { return };
        h.index.extend(batch);
        b.apply_index();
        for (v, top) in views.iter().zip(tops) {
            self.views.get_mut(v).expect("listed above").index_changed(&b.rope, top);
        }
        let wanted = b.huge.as_mut().filter(|_| b.rope.is_indexed()).and_then(|h| h.wanted.take());
        // Who has moved on meanwhile stays there.
        if let Some((view, line, col, at)) = wanted
            && self.views.get(&view).is_some_and(|v| v.selection.iter().eq([&Region::caret(at)]))
        {
            self.go_to(view, line, col);
        }
        self.redraw = true;
    }

    pub fn detect_syntax(&mut self, view: ViewId) {
        let b = self.buffer(view);
        let first = b.rope.text(0..b.rope.line_end(0).min(512));
        let name = b.file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
        if let Some(s) = self.prefs.syntaxes.detect(name.as_deref(), &first) {
            let path = s.path.clone();
            self.set_syntax(view, &path);
        }
    }

    /// Guesses the indentation from the text.
    pub fn detect_indentation(&mut self, view: ViewId, tell: bool) {
        if !tell && !self.view(view).settings.bool("detect_indentation", true) {
            return;
        }
        let rope = &self.buffer(view).rope;
        let text = rope.text(0..rope.len().min(256 * 1024));
        let (mut tabs, mut spaces) = (0usize, [0usize; 9]);
        let mut last = 0;
        for line in text.lines().take(4000).filter(|l| !l.trim().is_empty()) {
            if line.starts_with('\t') {
                tabs += 1;
                last = 0;
                continue;
            }
            let n = line.len() - line.trim_start_matches(' ').len();
            let step = n.abs_diff(last);
            if n > 0 && (2..=8).contains(&step) {
                spaces[step] += 1;
            }
            if n > 0 {
                spaces[0] += 1;
            }
            last = n;
        }
        let size = (2..=8).max_by_key(|n| (spaces[*n], usize::MAX - n)).filter(|n| spaces[*n] > 0);
        let mut m = (*self.buffer(view).settings).clone();
        if tabs > spaces[0] {
            m.insert("translate_tabs_to_spaces", false);
        } else if let Some(n) = size {
            m.insert("translate_tabs_to_spaces", true);
            m.insert("tab_size", n as i64);
        } else {
            return;
        }
        let id = self.view(view).buffer;
        self.buffer_mut(view).settings = Arc::new(m);
        for v in self.views_of(id) {
            self.refresh_settings(v);
        }
        if tell {
            let o = &self.view(view).options;
            let text =
                if o.spaces { format!("Detected {} spaces", o.tab_size) } else { "Detected tabs".into() };
            self.status(None, &text);
        }
    }

    pub fn go_to(&mut self, view: ViewId, line: usize, col: usize) {
        let b = self.buffer(view);
        let start = b.rope.line_to_byte(line.max(1) - 1);
        let end = b.rope.line_end(start);
        let mut at = start;
        for _ in 1..col {
            at = b.rope.next_char(at).min(end);
        }
        self.set_selection(view, Selection::single(Region::caret(at)));
        let (v, b) = self.both(view);
        v.show(&b.rope, at, true);
        // Until all lines are counted, this is only near the right place.
        let is_guess = !b.rope.is_indexed();
        if let Some(h) = &mut self.buffer_mut(view).huge {
            h.wanted = is_guess.then_some((view, line, col, at));
        }
    }

    // Saving

    /// Saves the file. A huge one is written in the background, and then this
    /// only tells whether that has begun.
    pub fn save(&mut self, view: ViewId) -> bool {
        self.save_then(view, Box::new(|_, _| {}))
    }

    pub fn save_then(&mut self, view: ViewId, then: Saved) -> bool {
        let Some(path) = self.buffer(view).file.clone() else {
            self.save_as(view, move |app, v| {
                let saved = !app.buffer(v).is_dirty();
                then(app, saved);
            });
            return true;
        };
        if self.buffer(view).saving.is_some() {
            let window = self.window_of(view);
            self.status(window, "The file is still being saved");
            then(self, false);
            return false;
        }
        // What plugins still do is too late for this one.
        let id = self.buffer(view).id;
        self.plugins.saves.remove(&id);
        self.emit(Event::PreSave(view));
        self.write(view, path, then)
    }

    /// Saves a file for the user, who does not mind if plugins need a moment before
    /// that. They get it with [`App::hold_save`].
    pub fn save_when_ready(&mut self, view: ViewId) {
        let b = self.buffer(view);
        let id = b.id;
        if b.file.is_none() || b.saving.is_some() {
            self.save(view);
            return;
        }
        if self.plugins.saves.contains_key(&id) {
            return;
        }
        self.plugins.saves.insert(id, HeldSave { view, asking: true, by: vec![] });
        self.emit(Event::PreSave(view));
        if let Some(s) = self.plugins.saves.get_mut(&id) {
            s.asking = false;
            if s.by.is_empty() {
                self.release_save(id);
            }
        }
    }

    /// Can plugins hold back the save that they are told of?
    pub fn can_hold_save(&self, view: ViewId) -> bool {
        self.plugins.saves.get(&self.buffer(view).id).is_some_and(|s| s.asking)
    }

    /// The file is not saved before [`App::finish_save`], or until this much time has
    /// passed. Nothing if it does not wait.
    pub fn hold_save(&mut self, view: ViewId, limit: Duration) -> Option<u64> {
        if !self.can_hold_save(view) {
            return None;
        }
        let (id, hold) = (self.buffer(view).id, self.next_id());
        self.plugins.saves.get_mut(&id)?.by.push(hold);
        self.after(limit, move |app| {
            if app.is_save_held(hold) {
                app.finish_save(hold);
                if app.buffers.get(&id).is_some_and(|b| !b.is_dirty())
                    && let Some(v) = app.views_of(id).first().copied()
                {
                    let text = format!("Saved {}, but a plugin took too long", app.buffer(v).display_name());
                    app.status(app.window_of(v), &text);
                }
            }
        });
        Some(hold)
    }

    /// Does the file still wait for this plugin?
    pub fn is_save_held(&self, hold: u64) -> bool {
        self.plugins.saves.values().any(|s| s.by.contains(&hold))
    }

    pub fn finish_save(&mut self, hold: u64) {
        let Some((id, s)) = self.plugins.saves.iter_mut().find(|(_, s)| s.by.contains(&hold)) else { return };
        s.by.retain(|h| *h != hold);
        if s.by.is_empty() && !s.asking {
            let id = *id;
            self.release_save(id);
        }
    }

    /// Saves a file at once that waits for plugins. Returns whether there was one.
    pub fn release_save(&mut self, id: BufferId) -> bool {
        let Some(s) = self.plugins.saves.remove(&id) else { return false };
        let view = Some(s.view).filter(|v| self.views.get(v).is_some_and(|v| v.buffer == id));
        let Some(view) = view.or_else(|| self.views_of(id).first().copied()) else { return false };
        let Some(path) = self.buffer(view).file.clone() else { return false };
        self.write(view, path, Box::new(|_, _| {}));
        true
    }

    fn write(&mut self, view: ViewId, path: PathBuf, then: Saved) -> bool {
        self.clean_up(view);
        let b = self.buffer(view);
        if b.huge.is_some() {
            self.save_huge(view, path, then);
            return true;
        }
        let atomic = self.view(view).settings.bool("atomic_save", true);
        let result = save::save(&b.rope, &path, b.encoding, b.line_ending, atomic);
        let revision = self.buffer_mut(view).close_step();
        let ok = self.saved(view, &path, revision, result);
        then(self, ok);
        ok
    }

    fn save_huge(&mut self, view: ViewId, path: PathBuf, then: Saved) {
        let handle = self.handle();
        let b = self.buffer_mut(view);
        let done = Arc::new(AtomicUsize::new(0));
        b.saving = Some(Saving { done: done.clone(), then: vec![then] });
        // Edits go on meanwhile. They do not change this copy.
        let (rope, revision, id) = (b.rope.clone(), b.close_step(), b.id);
        self.redraw = true;
        std::thread::spawn(move || {
            let mut progress = |n| {
                done.store(n, Ordering::Relaxed);
                true
            };
            let result = save::save_streaming(&rope, &path, &mut progress).map(|_| ());
            handle.post(move |app| {
                let Some(saving) = app.buffers.get_mut(&id).and_then(|b| b.saving.take()) else { return };
                let Some(view) = app.views_of(id).first().copied() else { return };
                let ok = app.saved(view, &path, revision, result);
                for then in saving.then {
                    then(app, ok);
                }
            });
        });
    }

    fn saved(&mut self, view: ViewId, path: &Path, revision: u64, result: std::io::Result<()>) -> bool {
        self.redraw = true;
        if let Err(e) = result {
            let text = format!("Unable to save {}: {e}", path.display());
            self.effects.push(Effect::Ask(text, vec!["OK".into()], Box::new(|_, _| {})));
            return false;
        }
        let b = self.buffer_mut(view);
        b.stamp = Stamp::read(path).ok();
        b.mark_saved_at(revision);
        if b.huge.is_none() {
            let text = b.rope.clone();
            b.set_reference(|r| r.file = Some(text));
        }
        self.check_git(view);
        let window = self.window_of(view);
        self.status(window, &format!("Saved {}", path.display()));
        self.file_written(path);
        self.emit(Event::PostSave(view));
        true
    }

    /// Follows changes to the user's own configuration.
    pub fn file_written(&mut self, path: &Path) {
        if let Ok(stamp) = Stamp::read(path) {
            self.written.insert(path.to_owned(), stamp);
        }
        let Ok(rel) = path.strip_prefix(self.prefs.paths.packages()) else { return };
        let rel = format!("Packages/{}", rel.to_string_lossy());
        let ext = path.extension().unwrap_or_default().to_string_lossy().into_owned();
        if rel.split('/').any(|d| d.starts_with(".") || matches!(d, "__pycache__" | "node_modules")) {
            return;
        }
        let known = self.prefs.packages.contains(&rel);
        match ext.as_str() {
            // Files that come or go change the list of all files.
            _ if known != path.is_file() => self.reload_packages(),
            // The settings of a syntax also tell which files it is for.
            "sublime-settings"
                if rel.starts_with("Packages/User/")
                    && self
                        .prefs
                        .syntaxes
                        .syntaxes()
                        .iter()
                        .any(|s| path.file_stem() == Some(s.file_stem().as_ref())) =>
            {
                self.reload_packages()
            }
            "sublime-settings" | "sublime-color-scheme" | "tmTheme" | "sublime-theme" => {
                self.reload_settings()
            }
            "sublime-keymap"
            | "sublime-mousemap"
            | "sublime-syntax"
            | "tmLanguage"
            | "sublime-snippet"
            | "sublime-completions"
            | "sublime-build"
            | "sublime-commands"
            | "sublime-menu"
            | "tmPreferences"
            | "sublime-macro"
            | "json" => self.reload_packages(),
            _ => {}
        }
        for h in self.plugins.hosts.clone() {
            h.file_changed(self, &rel);
        }
    }

    /// Calls back when all of the views are closed.
    pub fn when_closed(&mut self, views: Vec<ViewId>, done: Box<dyn FnOnce()>) {
        self.waiting.push((views, done));
        self.check_waiting();
    }

    pub(crate) fn check_waiting(&mut self) {
        for (views, done) in std::mem::take(&mut self.waiting) {
            if views.iter().any(|v| self.views.contains_key(v)) {
                self.waiting.push((views, done));
            } else {
                done();
            }
        }
    }

    /// Reads all packages again, for example after one was installed.
    pub fn reload_packages(&mut self) {
        let dark = self.prefs.dark;
        let new = crate::prefs::Prefs::load(self.prefs.paths.clone(), self.prefs.bundle.clone());
        new.keep_unsaved(&self.prefs);
        self.prefs = new;
        self.prefs.dark = dark;
        self.completions.forget();
        let (set, meta) = (self.prefs.syntaxes.clone(), self.prefs.metadata.clone());
        for b in self.buffers.values_mut() {
            let syntax = b.syntax().to_owned();
            b.set_syntax(set.clone(), meta.clone(), &syntax);
        }
        self.load_metadata();
        for v in self.views.keys().copied().collect::<Vec<_>>() {
            self.refresh_settings(v);
        }
        self.effects.push(Effect::ThemeChanged);
        self.effects.push(Effect::MenuChanged);
    }

    /// Reads metadata on another thread, as it is not needed for a first look.
    pub fn load_metadata(&mut self) {
        let (packages, handle) = (self.prefs.packages.clone(), self.handle());
        std::thread::spawn(move || {
            let meta = Arc::new(crate::metadata::Metadata::load(&packages));
            handle.post(move |app| app.set_metadata(meta));
        });
    }

    fn clean_up(&mut self, view: ViewId) {
        let s = &self.view(view).settings;
        let trim = match s.get("trim_trailing_white_space_on_save") {
            Some(v) => v.truthy() && v.as_str() != Some("none"),
            None => false,
        };
        let newline = s.bool("ensure_newline_at_eof_on_save", false);
        if self.buffer(view).huge.is_some() || !(trim || newline) {
            return;
        }
        let args = Value::Object(Map::new());
        if trim {
            self.run_text(view, "trim_trailing_white_space", &args);
        }
        let rope = self.rope(view);
        if newline && !rope.is_empty() && rope.byte_at(rope.len() - 1) != Some(b'\n') {
            self.run_text(view, "add_final_newline", &args);
        }
    }

    pub fn save_as(&mut self, view: ViewId, done: impl FnOnce(&mut App, ViewId) + 'static) {
        let Some(window) = self.window_of(view) else { return };
        let b = self.buffer(view);
        let own = self.view(view).settings.str("default_dir").filter(|d| !d.is_empty()).map(PathBuf::from);
        let directory = b.file.as_ref().and_then(|f| f.parent()).map(Path::to_owned).or(own);
        let directory =
            directory.or_else(|| Some(self.window(window)?.side_bar.folders.first()?.path.clone()));
        let mut name = b.display_name();
        if name.is_empty() {
            let line = b.rope.text(0..b.rope.line_end(0).min(60));
            let clean: String = line.trim().chars().filter(|c| !matches!(c, '/' | ':' | '\\')).collect();
            name = if clean.is_empty() { "untitled".into() } else { clean };
            let info = self.prefs.syntaxes.by_path(self.buffer(view).syntax());
            if !name.contains('.')
                && let Some(ext) = info.and_then(|i| i.extensions.first())
            {
                name = format!("{name}.{ext}");
            }
        }
        let finish = move |app: &mut App, paths: Vec<PathBuf>| {
            let Some(path) = paths.into_iter().next() else { return };
            app.save_to_then(view, &path, Box::new(move |app, _| done(app, view)));
        };
        self.effects.push(Effect::Dialog(window, FileDialog::Save { directory, name }, Box::new(finish)));
    }

    /// The file gets another encoding when it is saved.
    pub(crate) fn set_encoding(&mut self, view: ViewId, encoding: Encoding) {
        let b = self.buffer_mut(view);
        if b.encoding != encoding && b.huge.is_none() {
            b.encoding = encoding;
            b.mark_unsaved();
        }
    }

    pub fn save_to(&mut self, view: ViewId, path: &Path) {
        self.save_to_then(view, path, Box::new(|_, _| {}));
    }

    fn save_to_then(&mut self, view: ViewId, path: &Path, then: Saved) {
        if !self.views.contains_key(&view) {
            return;
        }
        let b = self.buffer_mut(view);
        let new = b.file.is_none();
        let old = (b.file.replace(path.to_owned()), std::mem::take(&mut b.scratch));
        let file = path.to_owned();
        let next = move |app: &mut App, ok| {
            if ok && app.views.contains_key(&view) {
                if new || app.buffer(view).syntax() == crate::app::PLAIN_TEXT {
                    app.detect_syntax(view);
                }
                app.remember_file(&file);
            } else if !ok && app.views.contains_key(&view) {
                // It still is what it was.
                let b = app.buffer_mut(view);
                (b.file, b.scratch) = old;
            }
            then(app, ok);
        };
        self.save_then(view, Box::new(next));
    }

    /// A file or folder is somewhere else now, and so are those that are open.
    pub fn follow_file(&mut self, old: &Path, new: &Path) {
        for b in self.buffers.values_mut() {
            if let Some(rest) = b.file.as_ref().and_then(|f| f.strip_prefix(old).ok()) {
                let own = rest.as_os_str().is_empty();
                b.file = Some(if own { new.to_owned() } else { new.join(rest) });
                b.missing = false;
            }
        }
        self.redraw = true;
    }

    /// Looks whether the file was changed by another program.
    pub fn check_file(&mut self, view: ViewId) {
        self.check_git(view);
        let b = self.buffer(view);
        if b.saving.is_some() {
            return;
        }
        let Some(path) = &b.file else { return };
        // Another program may make a new file meanwhile. Others have no stamp
        // because they are still being loaded.
        let stamp = b.stamp;
        if stamp.is_none() && !b.is_new {
            return;
        }
        let now = Stamp::read(path);
        let missing =
            stamp.is_some() && now.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if missing != b.missing {
            self.buffer_mut(view).missing = missing;
            self.redraw = true;
        }
        let Ok(now) = now else { return };
        let b = self.buffer(view);
        if Some(now) == stamp {
            return;
        }
        if b.is_dirty() {
            let name = b.display_name();
            // Ask only once for each change.
            self.buffer_mut(view).stamp = Some(now);
            let text = format!("{name} was changed by another program. Load it again and lose your changes?");
            let done = move |app: &mut App, choice: usize| {
                if choice == 0 && app.views.contains_key(&view) {
                    app.revert(view);
                }
            };
            self.effects.push(Effect::Ask(
                text,
                vec!["Reload".into(), "Keep My Changes".into()],
                Box::new(done),
            ));
        } else {
            self.revert(view);
        }
    }

    /// What a window is called outside of it: its tab and its project.
    pub fn window_title(&self, window: WindowId) -> String {
        let Some(w) = self.window(window) else { return String::new() };
        let folder = w.side_bar.folders.first().and_then(|f| f.path.file_name());
        let project = w.project_file.as_ref().and_then(|p| p.file_stem()).or(folder);
        let project = project.map(|p| p.to_string_lossy().into_owned());
        let name = w.active_view().map(|v| self.buffer(v).title());
        match (name, project) {
            (Some(n), Some(p)) => format!("{n} — {p}"),
            (Some(n), None) => n,
            (None, Some(p)) => p,
            (None, None) => "Remex".into(),
        }
    }

    /// Loads the file again, keeping the cursors.
    pub fn revert(&mut self, view: ViewId) {
        let b = self.buffer(view);
        let Some(path) = b.file.clone() else { return };
        let encoding = b.encoding;
        if b.huge.is_some() {
            return self.load_file(view, None);
        }
        let Ok(new) = load(&path, encoding, Some(encoding), u64::MAX) else { return };
        if self.completions.is_visible(view) {
            self.completions.hide();
        }
        // Only what differs is replaced, so undo and cursors survive.
        let (old, len) = (self.rope(view), new.rope.len());
        let a = old.bytes(0..old.len());
        let b = new.rope.bytes(0..len);
        let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        let prefix = new.rope.floor_char(old.floor_char(prefix));
        let room = a.len().min(b.len()) - prefix;
        let mut suffix = a.iter().rev().zip(b.iter().rev()).take(room).take_while(|(x, y)| x == y).count();
        while suffix > 0 && !remex_text::metrics::is_char_start(a[a.len() - suffix]) {
            suffix -= 1;
        }
        let selection = self.view(view).selection.clone();
        self.buffer_mut(view).begin("revert", &Value::Null, &selection);
        let end = a.len() - suffix;
        self.edit_all(view, &[(prefix..end, b[prefix..len - suffix].to_vec())]);
        // Carets in front of the new text stay there.
        let to = |p: usize| match p {
            p if p <= prefix => p,
            p if p >= end => p + len - a.len(),
            p => new.rope.floor_char(p.min(len - suffix)),
        };
        self.select(view, selection.iter().map(|r| Region::new(to(r.a), to(r.b))).collect());
        let selection = self.view(view).selection.clone();
        let buffer = self.buffer_mut(view);
        buffer.end(&selection);
        buffer.stamp = new.stamp;
        buffer.mark_saved();
        let text = buffer.rope.clone();
        buffer.set_reference(|r| r.file = Some(text));
        if a.len() != len || prefix < len {
            self.emit(Event::Modified(view));
        }
        self.redraw = true;
    }

    // Closing

    /// Closes tabs one after another, asking about unsaved changes.
    pub fn close_views(&mut self, views: Vec<ViewId>, then: Box<dyn FnOnce(&mut App)>) {
        self.close_after(views, vec![], then);
    }

    /// Asks about some views, and closes them with those that need no question
    /// once everything is answered.
    fn close_after(
        &mut self,
        mut views: Vec<ViewId>,
        mut ready: Vec<ViewId>,
        then: Box<dyn FnOnce(&mut App)>,
    ) {
        while !views.is_empty() {
            let view = views.remove(0);
            if !self.views.contains_key(&view) {
                continue;
            }
            let last = self.views_of(self.buffer(view).id).iter().all(|v| *v == view || ready.contains(v));
            if last {
                // Someone who saves and closes at once is not to be asked about it.
                self.release_save(self.buffer(view).id);
            }
            if last && let Some(s) = &mut self.buffer_mut(view).saving {
                // Wait for the file, then look again.
                s.then.push(Box::new(move |app, ok| {
                    if ok {
                        views.insert(0, view);
                        app.close_after(views, ready, then);
                    }
                }));
                return;
            }
            let b = self.buffer(view);
            if !(b.is_dirty() && !b.scratch && last && !(b.file.is_none() && b.rope.is_empty())) {
                ready.push(view);
                continue;
            }
            let name = b.display_name();
            let name = if name.is_empty() { "untitled".to_owned() } else { name };
            if let Some(w) = self.window_of(view) {
                self.activate(w, view);
            }
            let done = move |app: &mut App, choice: usize| match choice {
                // It was closed in another way while the question was there.
                _ if !app.views.contains_key(&view) => {}
                0 if app.buffer(view).file.is_some() => {
                    let next = move |app: &mut App, ok| {
                        if ok {
                            views.insert(0, view);
                            app.close_after(views, ready, then);
                        }
                    };
                    app.save_then(view, Box::new(next));
                }
                0 => app.save_as(view, move |app, view| {
                    if !app.buffer(view).is_dirty() {
                        ready.push(view);
                        app.close_after(views, ready, then);
                    }
                }),
                1 => {
                    ready.push(view);
                    app.close_after(views, ready, then);
                }
                _ => {}
            };
            let text = format!("Save changes to {name} before closing?");
            let buttons = ["Save", "Don't Save", "Cancel"].map(str::to_owned).to_vec();
            self.effects.push(Effect::Ask(text, buttons, Box::new(done)));
            return;
        }
        ready.into_iter().for_each(|v| self.close_view(v));
        then(self);
    }

    /// Closes a tab without asking.
    pub fn close_view(&mut self, view: ViewId) {
        if !self.views.contains_key(&view) {
            return;
        }
        if self.views_of(self.buffer(view).id).len() == 1 {
            self.release_save(self.buffer(view).id);
        }
        self.emit(Event::PreClose(view));
        let to_right = !self.view(view).settings.bool("select_previous_tab_on_close", false);
        let file = self.buffer(view).file.clone();
        let at = self.view(view).selection.first().b;
        let mut shown = None;
        if let Some(w) = self.window_of(view).and_then(|w| self.window_mut(w)) {
            let was_active = w.active_view() == Some(view);
            w.closed.extend(file.map(|f| (f, at)));
            w.remove_view(view, to_right);
            if let Some(next) = w.active_view() {
                let focus = w.focus;
                w.focus_view(next);
                w.focus = focus;
                shown = was_active.then_some(next);
            }
        }
        self.drop_view(view);
        // A plugin may have closed that one, too.
        if let Some(next) = shown.filter(|v| self.views.contains_key(v)) {
            self.emit(Event::Activated(next));
        }
        self.redraw = true;
    }

    fn drop_view(&mut self, view: ViewId) {
        self.emit(Event::Close(view));
        let Some(v) = self.views.remove(&view) else { return };
        if !self.views.values().any(|o| o.buffer == v.buffer) {
            self.buffers.remove(&v.buffer);
        }
        if let Some(f) = v.page.and_then(|p| p.on_close) {
            f(self);
        }
        self.check_waiting();
    }

    /// Closes a window. Unsaved text is kept in the session if hot exit is on.
    pub fn close_window(&mut self, window: WindowId) {
        let Some(w) = self.window(window) else { return };
        if self.quits_with_last_window && self.windows.len() == 1 {
            return self.quit();
        }
        let views: Vec<ViewId> = w.tabs().collect();
        self.emit(Event::PreCloseWindow(window));
        self.close_views(views, Box::new(move |app| app.discard_window(window)));
    }

    pub fn discard_window(&mut self, window: WindowId) {
        let Some(i) = self.windows.iter().position(|w| w.id == window) else { return };
        let w = self.windows.remove(i);
        for v in w.tabs().chain(w.widgets.values().copied()).chain(w.overlay.as_ref().map(|o| o.input)) {
            self.drop_view(v);
        }
        if self.active_window == Some(window) {
            self.active_window = self.windows.last().map(|w| w.id);
        }
        self.effects.push(Effect::CloseWindow(window));
    }

    // Folders

    pub fn filters(&self, window: WindowId) -> Filters {
        let mut layers = self.prefs.global_layers();
        let project =
            self.window(window).and_then(|w| w.project.as_ref()?.get("settings")).and_then(Value::as_object);
        layers.extend(project.map(|m| Arc::new(m.clone())));
        let s = remex_config::Settings::new(layers);
        Filters {
            file_exclude: s.strings("file_exclude_patterns"),
            folder_exclude: s.strings("folder_exclude_patterns"),
            binary: s.strings("binary_file_patterns"),
        }
    }

    pub fn add_folder(&mut self, window: WindowId, path: &Path) {
        let filters = self.filters(window);
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        let Some(w) = self.window_mut(window) else { return };
        if !w.side_bar.folders.iter().any(|f| f.path == path) {
            w.side_bar.folders.push(Folder::new(path.clone()));
            w.side_bar.expand(&path, &filters);
            w.side_bar_visible = true;
            remember(&mut self.recent_folders, &path, 30);
            self.folders_changed(window);
        }
    }

    pub fn folders_changed(&mut self, window: WindowId) {
        self.index_folders(window);
        self.effects.push(Effect::MenuChanged);
        self.redraw = true;
    }
}
