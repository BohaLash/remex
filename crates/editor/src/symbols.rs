//! Symbols of the open file and of whole projects.

use crate::app::App;
use crate::highlight::{Highlighter, Symbol};
use crate::metadata::{Metadata, SymbolKind};
use crate::view::ViewId;
use crate::window::{Jump, WindowId};
use remex_syntax::{SyntaxSet, scope_names};
use remex_text::Rope;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

/// Larger files are not indexed.
const MAX_FILE: u64 = 1 << 20;

/// A place where a name is defined or used.
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub path: PathBuf,
    /// Line and column, starting at 1.
    pub line: usize,
    pub column: usize,
    pub kind: Kind,
}

/// Rough kind of a symbol, for icons and colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Ambiguous,
    Keyword,
    Type,
    Function,
    Namespace,
    Navigation,
    Markup,
    Variable,
    Snippet,
}

impl Kind {
    pub fn of_scope(names: &[&str]) -> Kind {
        for n in names.iter().rev() {
            let has = |p: &str| n.starts_with(p);
            if has("entity.name.function") || has("variable.function") || has("support.function") {
                return Kind::Function;
            }
            if has("entity.name.namespace") || has("entity.name.module") {
                return Kind::Namespace;
            }
            if has("entity.name.section") || has("entity.name.label") {
                return Kind::Navigation;
            }
            if has("entity.name.tag") || has("entity.other.attribute-name") {
                return Kind::Markup;
            }
            if has("entity.name.constant") || has("variable") || has("entity.name.enum-constant") {
                return Kind::Variable;
            }
            if has("entity.name") || has("storage.type") || has("support.type") || has("support.class") {
                return Kind::Type;
            }
        }
        Kind::Ambiguous
    }

    /// Class for themes and the letter shown.
    pub fn style(self) -> (&'static str, &'static str) {
        match self {
            Kind::Ambiguous => ("kind_ambiguous", ""),
            Kind::Keyword => ("kind_keyword", "k"),
            Kind::Type => ("kind_type", "t"),
            Kind::Function => ("kind_function", "f"),
            Kind::Namespace => ("kind_namespace", "a"),
            Kind::Navigation => ("kind_navigation", "n"),
            Kind::Markup => ("kind_markup", "m"),
            Kind::Variable => ("kind_variable", "v"),
            Kind::Snippet => ("kind_snippet", "s"),
        }
    }
}

struct IndexedFile {
    time: Option<SystemTime>,
    /// Name, line, column, kind, and whether it is a definition.
    symbols: Vec<(String, usize, usize, Kind, bool)>,
}

#[derive(Default)]
pub struct Index {
    files: HashMap<PathBuf, IndexedFile>,
    /// All project files, for Goto Anything.
    pub project_files: HashMap<WindowId, Arc<Vec<PathBuf>>>,
    cancel: HashMap<WindowId, Arc<AtomicBool>>,
    pub running: usize,
}

fn index_file(path: &Path, set: &Arc<SyntaxSet>, meta: &Arc<Metadata>) -> Option<IndexedFile> {
    let info = std::fs::metadata(path).ok()?;
    let name = path.file_name()?.to_string_lossy();
    if info.len() > MAX_FILE {
        return None;
    }
    let syntax = set.by_file_name(&name)?.path.clone();
    let bytes = std::fs::read(path).ok()?;
    if memchr::memchr(0, &bytes[..bytes.len().min(1024)]).is_some() {
        return None;
    }
    let rope = Rope::from_vec(bytes);
    let mut h = Highlighter::new(set.clone(), meta.clone(), &syntax, &rope);
    h.advance(&rope, usize::MAX - 1, Duration::from_secs(2));
    let mut symbols = Vec::new();
    for s in h.symbols(&rope).into_iter().filter(|s| s.kind.definition || s.kind.reference) {
        let name = meta.symbol_name(&s.name, s.scope, true);
        if !name.is_empty() && name.len() < 200 {
            symbols.push((
                name,
                s.line + 1,
                s.start + 1,
                Kind::of_scope(&scope_names(s.scope)),
                s.kind.definition,
            ));
        }
    }
    Some(IndexedFile { time: info.modified().ok(), symbols })
}

impl Index {
    pub fn find(&self, name: &str, definitions: bool) -> Vec<Location> {
        let mut out: Vec<Location> = Vec::new();
        for (path, f) in &self.files {
            out.extend(f.symbols.iter().filter(|s| s.4 == definitions && s.0 == name).map(|s| Location {
                path: path.clone(),
                line: s.1,
                column: s.2,
                kind: s.3,
            }));
        }
        out.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        out
    }

    /// All definitions below the folders of a window.
    pub fn definitions(&self) -> Vec<(&str, Location)> {
        let mut out = Vec::new();
        for (path, f) in &self.files {
            for s in f.symbols.iter().filter(|s| s.4) {
                out.push((&s.0[..], Location { path: path.clone(), line: s.1, column: s.2, kind: s.3 }));
            }
        }
        out.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.path.cmp(&b.1.path)));
        out
    }

    pub(crate) fn forget_files(&mut self) {
        self.files.clear();
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

impl App {
    /// Lists the files of a window's folders and indexes their symbols.
    pub fn index_folders(&mut self, window: WindowId) {
        let Some(w) = self.window(window) else { return };
        let folders = w.side_bar.folders.clone();
        let filters = self.filters(window);
        let prefs = self.prefs.global();
        let wanted = prefs.bool("index_files", true);
        let gitignore = prefs.bool("index_exclude_gitignore", true);
        let threads = match prefs.int("index_workers", 0) {
            0 => std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1)),
            n => n.clamp(1, 16) as usize,
        };
        let (set, meta) = (self.prefs.syntaxes.clone(), self.prefs.metadata.clone());
        let known: HashMap<PathBuf, Option<SystemTime>> =
            self.index.files.iter().map(|(p, f)| (p.clone(), f.time)).collect();
        let cancel: Arc<AtomicBool> = Arc::default();
        if let Some(old) = self.index.cancel.insert(window, cancel.clone()) {
            old.store(true, Ordering::Relaxed);
        }
        if folders.is_empty() {
            self.index.project_files.remove(&window);
            return;
        }
        self.index.running += 1;
        let handle = self.handle();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            crate::walk::walk(&folders, &filters, gitignore, &mut |p| {
                files.push(p);
                files.len() < 1_000_000 && !cancel.load(Ordering::Relaxed)
            });
            let files = Arc::new(files);
            let shared = files.clone();
            handle.post(move |app| {
                app.index.project_files.insert(window, shared);
                crate::quick::files_changed(app, window);
            });
            let next = AtomicUsize::new(0);
            if wanted {
                std::thread::scope(|s| {
                    for _ in 0..threads {
                        s.spawn(|| {
                            set_priority(false);
                            let mut batch = Vec::new();
                            while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                                if cancel.load(Ordering::Relaxed) {
                                    break;
                                }
                                let time = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                                if filters.is_binary(path) || known.get(path).is_some_and(|t| *t == time) {
                                    continue;
                                }
                                batch.extend(index_file(path, &set, &meta).map(|f| (path.clone(), f)));
                                if batch.len() >= 64 {
                                    let batch = std::mem::take(&mut batch);
                                    handle.post(move |app| app.index.files.extend(batch));
                                }
                            }
                            handle.post(move |app| app.index.files.extend(batch));
                        });
                    }
                });
            }
            handle.post(|app| app.index.running -= 1);
        });
    }

    /// Indexes one file again after it was saved.
    pub fn reindex(&mut self, path: PathBuf) {
        if !self.windows.iter().any(|w| w.side_bar.folder_of(&path).is_some()) {
            return;
        }
        let (set, meta, handle) = (self.prefs.syntaxes.clone(), self.prefs.metadata.clone(), self.handle());
        std::thread::spawn(move || {
            if let Some(f) = index_file(&path, &set, &meta) {
                handle.post(move |app| drop(app.index.files.insert(path, f)));
            }
        });
    }

    /// Symbols of a view with the names to show.
    pub fn symbols(&mut self, view: ViewId) -> Vec<(String, Symbol)> {
        self.symbols_of(view, false, |k| k.listed)
    }

    /// Where a view uses symbols, with the names to look up.
    pub fn references(&mut self, view: ViewId) -> Vec<(String, Symbol)> {
        self.symbols_of(view, true, |k| k.reference)
    }

    fn symbols_of(&mut self, v: ViewId, indexed: bool, are: fn(SymbolKind) -> bool) -> Vec<(String, Symbol)> {
        let b = self.buffer_mut(v);
        b.highlighter.advance(&b.rope, usize::MAX - 1, Duration::from_secs(1));
        let symbols = b.highlighter.symbols(&b.rope);
        let meta = &self.prefs.metadata;
        let these = symbols.into_iter().filter(|s| are(s.kind));
        these.map(|s| (meta.symbol_name(&s.name, s.scope, indexed), s)).filter(|s| !s.0.is_empty()).collect()
    }

    // Jumping back

    pub fn add_jump(&mut self, view: ViewId) {
        self.add_jump_at(view, self.view(view).selection.first().b);
    }

    pub fn add_jump_at(&mut self, view: ViewId, at: usize) {
        let Some(window) = self.window_of(view) else { return };
        if self.view(view).is_widget() {
            return;
        }
        let jump = Jump { view, file: self.buffer(view).file.clone(), at };
        let w = self.window_mut(window).expect("found above");
        w.jumps.truncate(w.jump_at);
        if w.jumps.last() != Some(&jump) {
            w.jumps.push(jump);
        }
        if w.jumps.len() > 200 {
            w.jumps.remove(0);
        }
        w.jump_at = w.jumps.len();
    }

    pub fn jump(&mut self, window: WindowId, back: bool) {
        let Some(w) = self.window(window) else { return };
        let mut at = w.jump_at;
        if back && at == w.jumps.len() {
            // Remember where the way back began, to be able to return.
            if let Some(v) = w.active_view() {
                self.add_jump(v);
            }
            at = self.window(window).map_or(0, |w| w.jumps.len().saturating_sub(1));
        }
        let w = self.window_mut(window).expect("checked above");
        let to = if back { at.checked_sub(1) } else { Some(at + 1) };
        let Some(to) = to.filter(|t| *t < w.jumps.len()) else { return };
        w.jump_at = to;
        let target = w.jumps.get(to).cloned();
        let Some(j) = target else { return };
        let view = if self.views.contains_key(&j.view) {
            self.activate(window, j.view);
            Some(j.view)
        } else {
            j.file.and_then(|f| self.open_file(window, &f, Default::default()))
        };
        if let Some(v) = view {
            self.select(v, vec![crate::region::Region::caret(j.at)]);
            let (view, b) = self.both(v);
            view.show(&b.rope, j.at, true);
        }
    }
}

/// Tells the system whether the user waits for what this thread does. If not,
/// it may take a slow core and let everything else go first.
pub(crate) fn set_priority(waited_for: bool) {
    #[cfg(target_os = "macos")]
    // SAFETY: affects the calling thread only.
    unsafe {
        use libc::qos_class_t::{QOS_CLASS_USER_INITIATED, QOS_CLASS_UTILITY};
        let class = if waited_for { QOS_CLASS_USER_INITIATED } else { QOS_CLASS_UTILITY };
        libc::pthread_set_qos_class_self_np(class, 0);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = waited_for;
}
