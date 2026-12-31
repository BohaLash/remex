//! The whole state of the editor and access to it.

use crate::buffer::{Batch, Buffer, BufferId};
use crate::highlight::Highlighter;
use crate::keymap::{Condition, Key};
use crate::layout::Measure;
use crate::metadata::Metadata;
use crate::plugin::{Event, Plugins};
use crate::prefs::{Prefs, syntax_file};
use crate::region::{Region, Selection};
use crate::view::{Move, View, ViewId};
use crate::window::{BLANK, Focus, Window, WindowId};
use remex_config::{Map, Settings, Value};
use remex_text::Rope;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub type Task = Box<dyn FnOnce(&mut App) + Send>;
pub type PathsDone = Box<dyn FnOnce(&mut App, Vec<PathBuf>)>;
pub type ChoiceDone = Box<dyn FnOnce(&mut App, usize)>;

/// What the editor needs from the system right away.
pub trait Platform {
    /// Font metrics for the font named in the settings.
    fn measure(&self, settings: &Settings) -> Rc<dyn Measure>;
    fn clipboard(&self) -> Option<String>;
    fn set_clipboard(&self, text: &str);
    /// The text that was selected last, in systems that paste it with the
    /// middle button of the mouse.
    fn selected_elsewhere(&self) -> Option<String> {
        None
    }
    /// Wakes the main thread to run tasks.
    fn waker(&self) -> Arc<dyn Fn() + Send + Sync>;
    /// Finds misspelled words in the background. Without a language it is found
    /// out from the texts.
    fn check_spelling(&self, _texts: Vec<String>, _language: Option<String>, done: crate::spell::Checked) {
        done(vec![]);
    }
    fn suggest_spelling(&self, _word: &str, _language: Option<String>) -> Vec<String> {
        vec![]
    }
    fn spelling_languages(&self) -> Vec<String> {
        vec![]
    }
}

/// Gets each font that is chosen, and nothing if none was.
pub type FontDone = Rc<dyn Fn(&mut App, Option<(String, f64)>)>;

#[derive(Clone, Debug, PartialEq)]
pub enum FileDialog {
    Open { folders: bool, files: bool, multiple: bool, directory: Option<PathBuf> },
    Save { directory: Option<PathBuf>, name: String },
}

/// Requests that the platform handles once the current event is done.
pub enum Effect {
    OpenWindow(WindowId),
    CloseWindow(WindowId),
    BringToFront(WindowId),
    Dialog(WindowId, FileDialog, PathsDone),
    /// Text, buttons, and what to do with the index of the one chosen. The
    /// last button is the one for escape.
    Ask(String, Vec<String>, ChoiceDone),
    /// Lets the user choose a font, starting with this one and its size.
    ChooseFont(String, Option<f64>, FontDone),
    OpenUrl(String),
    Reveal(PathBuf),
    Trash(PathBuf),
    ContextMenu(WindowId, String),
    FullScreen(WindowId),
    Minimize(WindowId),
    /// Makes a window as large as the screen, or as it was before.
    Maximize(WindowId),
    MenuChanged,
    ThemeChanged,
    Quit,
}

/// Lets other threads run code on the main thread.
#[derive(Clone)]
pub struct Handle {
    tx: Sender<Task>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Handle {
    pub fn post(&self, task: impl FnOnce(&mut App) + Send + 'static) {
        if self.tx.send(Box::new(task)).is_ok() {
            (self.wake)();
        }
    }
}

struct Timer {
    due: Instant,
    task: Box<dyn FnOnce(&mut App)>,
}

/// Find options shared by all windows.
#[derive(Clone, Debug, PartialEq)]
pub struct FindState {
    pub pattern: String,
    pub replacement: String,
    pub regex: bool,
    pub case: bool,
    pub word: bool,
    /// A pattern that came from a caret and is searched as a whole word.
    pub whole: Option<String>,
    pub wrap: bool,
    pub in_selection: bool,
    pub highlight: bool,
    pub preserve_case: bool,
    pub reverse: bool,
}

/// A small window of a plugin next to some text.
pub struct Popup {
    pub view: ViewId,
    pub at: usize,
    pub html: String,
    pub max_width: f32,
    pub max_height: f32,
    /// Is it above the text rather than below, where completions are?
    pub above: bool,
    pub on_navigate: Option<Rc<dyn Fn(&mut App, &str)>>,
    pub on_hide: Option<Rc<dyn Fn(&mut App)>>,
}

#[derive(Default)]
pub struct Macro {
    pub recording: bool,
    pub steps: Vec<(String, Value)>,
}

pub struct App {
    pub prefs: Prefs,
    pub platform: Box<dyn Platform>,
    pub buffers: HashMap<BufferId, Buffer>,
    pub views: HashMap<ViewId, View>,
    pub windows: Vec<Window>,
    pub active_window: Option<WindowId>,
    pub effects: Vec<Effect>,
    /// A command asks to select with the mouse, with these arguments.
    pub drag_select: Option<(ViewId, Value)>,
    pub plugins: Plugins,
    pub find: FindState,
    pub histories: HashMap<String, Vec<String>>,
    pub clipboard_history: Vec<String>,
    /// Text copied without a selection is pasted as whole lines.
    pub line_clipboard: Option<String>,
    pub macros: Macro,
    pub spelling: crate::spell::Spelling,
    pub completions: crate::complete::Completions,
    pub popup: Option<Popup>,
    pub index: crate::symbols::Index,
    pub build: crate::exec::BuildState,
    pub recent_files: Vec<PathBuf>,
    pub recent_folders: Vec<PathBuf>,
    pub recent_projects: Vec<PathBuf>,
    pub console: Vec<String>,
    /// Files written here, to tell them from what other programs change.
    pub(crate) written: HashMap<PathBuf, remex_text::source::Stamp>,
    /// Save the session now and then, not only when quitting.
    pub keeps_session: bool,
    pub(crate) session_due: bool,
    /// Where there is no menu without a window, closing the last one quits.
    pub quits_with_last_window: bool,
    /// Allows us to come to the front. Some desktops want this from whoever
    /// asked us to open something.
    pub activation: Option<String>,
    /// Whoever waits for files to be closed.
    pub(crate) waiting: Vec<(Vec<ViewId>, Box<dyn FnOnce()>)>,
    /// Keys typed so far of a longer binding.
    pub pending_keys: Vec<Key>,
    /// Something visible changed.
    pub redraw: bool,
    /// Time since the caret last moved, for blinking.
    pub caret_moved: Instant,
    /// Nesting of commands, to stop endless recursion.
    pub(crate) depth: usize,
    handle: Handle,
    tasks: Receiver<Task>,
    timers: Vec<Timer>,
    parsing: HashSet<BufferId>,
    next_id: u64,
}

impl App {
    pub fn new(prefs: Prefs, platform: Box<dyn Platform>) -> App {
        let (tx, tasks) = channel();
        let handle = Handle { tx, wake: platform.waker() };
        App {
            prefs,
            platform,
            buffers: HashMap::new(),
            views: HashMap::new(),
            windows: vec![],
            active_window: None,
            effects: vec![],
            drag_select: None,
            plugins: Plugins::default(),
            find: FindState {
                whole: None,
                pattern: String::new(),
                replacement: String::new(),
                regex: false,
                case: false,
                word: false,
                wrap: true,
                in_selection: false,
                highlight: true,
                preserve_case: false,
                reverse: false,
            },
            histories: HashMap::new(),
            clipboard_history: vec![],
            line_clipboard: None,
            macros: Macro::default(),
            spelling: Default::default(),
            completions: Default::default(),
            popup: None,
            index: Default::default(),
            build: Default::default(),
            recent_files: vec![],
            recent_folders: vec![],
            recent_projects: vec![],
            console: vec![],
            written: HashMap::new(),
            keeps_session: false,
            session_due: false,
            quits_with_last_window: false,
            activation: None,
            waiting: vec![],
            pending_keys: vec![],
            redraw: true,
            caret_moved: Instant::now(),
            depth: 0,
            handle,
            tasks,
            timers: vec![],
            parsing: HashSet::new(),
            next_id: 1,
        }
    }

    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Runs `task` on the main thread after a while.
    pub fn after(&mut self, delay: Duration, task: impl FnOnce(&mut App) + 'static) {
        self.timers.push(Timer { due: Instant::now() + delay, task: Box::new(task) });
        (self.handle.wake)();
    }

    /// When the next timer is due.
    pub fn next_timer(&self) -> Option<Instant> {
        self.timers.iter().map(|t| t.due).min()
    }

    /// Runs what other threads and timers have to do.
    pub fn run_tasks(&mut self) {
        while let Ok(task) = self.tasks.try_recv() {
            task(self);
        }
        let now = Instant::now();
        while let Some(i) = self.timers.iter().position(|t| t.due <= now) {
            let t = self.timers.swap_remove(i);
            (t.task)(self);
        }
        self.parse_in_background();
    }

    /// Waits for a task from another thread. For tests and scripts.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        let got = self.tasks.recv_timeout(timeout);
        let some = got.is_ok();
        if let Ok(task) = got {
            task(self);
        }
        self.run_tasks();
        some
    }

    pub fn log(&mut self, text: impl Into<String>) {
        self.console.push(text.into());
        if self.console.len() > 5000 {
            self.console.drain(..1000);
        }
        crate::cmd_window::console_changed(self);
    }

    // Lookup

    pub fn view(&self, id: ViewId) -> &View {
        &self.views[&id]
    }

    pub fn view_mut(&mut self, id: ViewId) -> &mut View {
        self.views.get_mut(&id).expect("view exists")
    }

    pub fn buffer(&self, view: ViewId) -> &Buffer {
        &self.buffers[&self.views[&view].buffer]
    }

    pub fn buffer_mut(&mut self, view: ViewId) -> &mut Buffer {
        self.buffers.get_mut(&self.views[&view].buffer).expect("buffers outlive their views")
    }

    pub fn both(&mut self, view: ViewId) -> (&mut View, &mut Buffer) {
        let v = self.views.get_mut(&view).expect("view exists");
        let b = self.buffers.get_mut(&v.buffer).expect("buffers outlive their views");
        (v, b)
    }

    pub fn rope(&self, view: ViewId) -> Rope {
        self.buffer(view).rope.clone()
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    pub fn window_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    /// Window that contains a view as a tab, an input or an output.
    pub fn window_of(&self, view: ViewId) -> Option<WindowId> {
        let has = |w: &&Window| {
            w.group_of(view).is_some()
                || w.widgets.values().any(|v| *v == view)
                || w.overlay.as_ref().is_some_and(|o| o.input == view)
        };
        self.windows.iter().find(has).map(|w| w.id)
    }

    pub fn focused_view(&self) -> Option<ViewId> {
        self.window(self.active_window?)?.focused_view()
    }

    // Windows and views

    pub fn new_window(&mut self) -> WindowId {
        let id = WindowId(self.next_id());
        let mut w = Window::new(id);
        if let Some(old) = self.active_window.and_then(|w| self.window(w)) {
            w.minimap_visible = old.minimap_visible;
            w.status_bar_visible = old.status_bar_visible;
            w.side_bar_width = old.side_bar_width;
        }
        self.windows.push(w);
        self.active_window = Some(id);
        self.effects.push(Effect::OpenWindow(id));
        self.redraw = true;
        self.emit(Event::NewWindow(id));
        id
    }

    /// Creates a buffer with a view that is not part of a window yet.
    pub fn new_view(&mut self, syntax: Option<&str>, element: Option<&str>) -> ViewId {
        let id = BufferId(self.next_id());
        let syntax = syntax.unwrap_or(PLAIN_TEXT);
        let h =
            Highlighter::new(self.prefs.syntaxes.clone(), self.prefs.metadata.clone(), syntax, &Rope::new());
        self.buffers.insert(id, Buffer::new(id, h));
        self.view_for(id, element)
    }

    /// Adds a view to an existing buffer.
    pub fn view_for(&mut self, buffer: BufferId, element: Option<&str>) -> ViewId {
        let id = ViewId(self.next_id());
        let layers = self.layers(buffer, element);
        let settings = Settings::new(layers);
        let measure = self.platform.measure(&settings);
        let mut view = View::new(id, buffer, settings, measure);
        view.element = element.map(str::to_owned);
        self.views.insert(id, view);
        self.syntax_changed(id);
        // The text may be there already.
        let (v, b) = self.both(id);
        v.relayout(&b.rope, None);
        id
    }

    /// Settings layers for views of a buffer, weakest first.
    fn layers(&self, buffer: BufferId, element: Option<&str>) -> Vec<Arc<Map>> {
        let mut layers = self.prefs.global_layers();
        let b = &self.buffers[&buffer];
        if let Some(name) = element {
            layers.push(self.prefs.settings_file("Widget.sublime-settings"));
            if name.starts_with("console") {
                layers.push(self.prefs.settings_file("Console.sublime-settings"));
            }
        }
        if element.is_none() {
            let project = self.windows.iter().find(|w| w.tabs().any(|v| self.views[&v].buffer == buffer));
            let project =
                project.and_then(|w| w.project.as_ref()?.get("settings")).and_then(Value::as_object);
            layers.extend(project.map(|m| Arc::new(m.clone())));
        }
        layers.push(self.prefs.syntax_settings(b.syntax()));
        layers.push(b.settings.clone());
        layers
    }

    /// The platform draws other fonts now, though the settings did not change.
    pub fn fonts_changed(&mut self) {
        for id in self.views.keys().copied().collect::<Vec<_>>() {
            let measure = self.platform.measure(&self.views[&id].settings);
            let (v, b) = self.both(id);
            v.relayout(&b.rope, Some(measure));
        }
        self.redraw = true;
    }

    /// Computes the settings of a view anew.
    pub fn refresh_settings(&mut self, view: ViewId) {
        let v = self.view(view);
        let layers = self.layers(v.buffer, v.element.as_deref());
        let v = self.view_mut(view);
        let font = |s: &Settings| {
            ["font_face", "font_size", "font_options", "line_padding_top", "line_padding_bottom"]
                .map(|k| s.get(k).cloned())
        };
        let compared = |s: &Settings| ["mini_diff", "git_diff_target"].map(|k| s.get(k).cloned());
        let before = font(&v.settings);
        let before_compared = compared(&v.settings);
        v.settings.set_layers(layers);
        let measure =
            (font(&v.settings) != before).then(|| self.platform.measure(&self.views[&view].settings));
        let other = compared(&self.view(view).settings) != before_compared;
        let (v, b) = self.both(view);
        if measure.is_some() {
            v.relayout(&b.rope, measure);
        }
        if other {
            self.compare_again(view);
        }
        let (v, b) = self.both(view);
        v.settings_changed(&b.rope);
        self.redraw = true;
        self.emit(Event::SettingsChanged(Some(view)));
    }

    /// To be called after a setting of the view itself was changed.
    pub fn view_setting_changed(&mut self, view: ViewId, key: &str) {
        if key == "syntax" {
            let name = self.view(view).settings.get(key);
            let name = name.and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
            self.set_syntax(view, &name);
        }
        if key.starts_with("font") || key.starts_with("line_padding") {
            let measure = self.platform.measure(&self.view(view).settings);
            let (v, b) = self.both(view);
            v.relayout(&b.rope, Some(measure));
        }
        if matches!(key, "mini_diff" | "git_diff_target") {
            self.compare_again(view);
        }
        let (v, b) = self.both(view);
        v.settings_changed(&b.rope);
        self.redraw = true;
        self.emit(Event::SettingsChanged(Some(view)));
    }

    /// Settings files changed on disk.
    pub fn reload_settings(&mut self) {
        self.prefs.forget_settings();
        for v in self.views.keys().copied().collect::<Vec<_>>() {
            self.refresh_settings(v);
        }
        self.effects.push(Effect::ThemeChanged);
        self.emit(Event::SettingsChanged(None));
        self.tell_mistakes();
    }

    /// Tells about settings that could not be read.
    pub fn tell_mistakes(&mut self) {
        // They are only read when they are needed.
        self.prefs.global();
        let all = self.prefs.errors.take();
        all.iter().for_each(|e| self.log(e));
        if let Some(e) = all.first() {
            self.status(None, e);
        }
    }

    /// A plugin sets or erases a setting of a file. That counts at once, even
    /// if it never saves the file.
    pub fn set_in_file(&mut self, name: &str, key: &str, value: Option<Value>) {
        self.prefs.set_unsaved(name, key, value, false);
        let for_all = name == "Preferences.sublime-settings";
        for v in self.views.keys().copied().collect::<Vec<_>>() {
            if for_all || syntax_file(self.buffer(v).syntax()) == name {
                self.refresh_settings(v);
            }
        }
        if for_all {
            self.effects.push(Effect::ThemeChanged);
        }
    }

    /// Sets a syntax by its path, or by another name that plugins use. One that
    /// is not there makes it plain text.
    pub fn set_syntax(&mut self, view: ViewId, name: &str) {
        if name.is_empty() {
            return;
        }
        let path = self.prefs.syntaxes.by_any_name(name).map(|s| s.path.clone());
        let path = path.unwrap_or_else(|| {
            self.log(format!("there is no syntax {name}"));
            PLAIN_TEXT.to_owned()
        });
        let (set, meta) = (self.prefs.syntaxes.clone(), self.prefs.metadata.clone());
        let b = self.buffer_mut(view);
        let (buffer, same) = (b.id, b.syntax() == path);
        if !same {
            b.set_syntax(set, meta, &path);
        }
        for v in self.views_of(buffer) {
            if !same {
                self.syntax_changed(v);
                self.refresh_settings(v);
            }
            // Plugins get back what they gave.
            if !name.starts_with("scope:") {
                self.view_mut(v).settings.set("syntax", name.into());
            }
        }
        self.redraw = true;
    }

    fn syntax_changed(&mut self, view: ViewId) {
        let syntax = self.buffer(view).syntax().to_owned();
        let scope = self.prefs.syntaxes.by_path(&syntax).map_or("text", |s| &s.scope).to_owned();
        let (v, b) = self.both(view);
        v.prose = scope.starts_with("text.") && !scope.contains("html") && !scope.contains("xml")
            || scope == "text";
        v.settings.set("syntax", syntax.into());
        v.settings_changed(&b.rope);
    }

    pub fn views_of(&self, buffer: BufferId) -> Vec<ViewId> {
        let mut out: Vec<ViewId> = self.views.values().filter(|v| v.buffer == buffer).map(|v| v.id).collect();
        out.sort_unstable();
        out
    }

    /// The input or output of a window with this name, created when missing.
    pub fn widget(&mut self, window: WindowId, name: &str) -> ViewId {
        if let Some(v) = self.window(window).and_then(|w| w.widgets.get(name)) {
            return *v;
        }
        let v = self.new_view(None, Some(name));
        self.buffer_mut(v).scratch = true;
        if let Some(w) = self.window_mut(window) {
            w.widgets.insert(name.to_owned(), v);
        }
        v
    }

    /// Metadata was read in the background.
    pub fn set_metadata(&mut self, meta: Arc<Metadata>) {
        self.prefs.metadata = meta.clone();
        for b in self.buffers.values_mut() {
            b.highlighter.set_metadata(meta.clone());
        }
        // It also tells which names are symbols.
        self.index.forget_files();
        self.windows.iter().map(|w| w.id).collect::<Vec<_>>().into_iter().for_each(|w| self.index_folders(w));
        self.redraw = true;
    }

    // Text

    /// Replaces ranges, given in ascending order, in the buffer of a view.
    /// All views of the buffer follow. Nothing happens if that would change
    /// lines that the view hides.
    pub fn edit(&mut self, view: ViewId, changes: &[(Range<usize>, Vec<u8>)]) -> Batch {
        let (v, b) = self.both(view);
        if changes.iter().any(|(r, text)| v.changes_hidden(&b.rope, r, text)) {
            self.status(None, "Some of this is in hidden lines, so nothing was changed");
            return Batch::default();
        }
        self.edit_all(view, changes)
    }

    /// The same, also in hidden lines.
    pub fn edit_all(&mut self, view: ViewId, changes: &[(Range<usize>, Vec<u8>)]) -> Batch {
        let b = self.buffer_mut(view);
        if b.read_only || changes.is_empty() {
            return Batch::default();
        }
        if self.plugins.wants_changes {
            self.buffer_mut(view).record(changes);
        }
        let batch = self.buffer_mut(view).apply(changes);
        self.follow(view, std::slice::from_ref(&batch));
        batch
    }

    fn follow(&mut self, view: ViewId, batches: &[Batch]) {
        let buffer = self.views[&view].buffer;
        let rope = self.buffers[&buffer].rope.clone();
        for v in self.views.values_mut().filter(|v| v.buffer == buffer) {
            for batch in batches {
                if v.id == view {
                    v.selection = v.selection.map(|r| batch.map_region(r));
                }
                v.edited(&rope, batch, v.id == view);
            }
        }
        self.redraw = true;
        self.caret_moved = Instant::now();
    }

    pub fn select(&mut self, view: ViewId, regions: Vec<Region>) {
        self.set_selection(view, Selection::new(regions));
    }

    pub fn set_selection(&mut self, view: ViewId, selection: Selection) {
        let (v, b) = self.both(view);
        let len = b.rope.len();
        v.selection = selection.map(|r| Region { a: r.a.min(len), b: r.b.min(len), x: r.x });
        v.reveal_selection(&b.rope);
        self.redraw = true;
        self.caret_moved = Instant::now();
    }

    pub fn undo(&mut self, view: ViewId, redo: bool) -> bool {
        let b = self.buffer(view);
        if !(if redo { b.can_redo() } else { b.can_undo() }) {
            return false;
        }
        // Moves since the last change are passed over.
        let now = b.revision;
        let v = self.view_mut(view);
        let mut selection = v.selection.clone();
        let (from, to) = v.move_lists(redo);
        while let Some(m) = from.pop_if(|m| m.revision == now) {
            selection = m.before.clone();
            to.push(m);
        }
        let b = self.buffer_mut(view);
        let before = b.rope.clone();
        let Some((batches, selection)) = (if redo { b.redo() } else { b.undo(selection) }) else {
            return false;
        };
        if self.plugins.wants_changes {
            self.buffer_mut(view).record_batches(&before, &batches);
        }
        self.follow(view, &batches);
        self.set_selection(view, selection);
        self.show_selection(view);
        true
    }

    /// Undoes or redoes the last command, also if it only changed the selection.
    pub fn soft_undo(&mut self, view: ViewId, redo: bool) -> bool {
        let now = self.buffer(view).revision;
        let (from, to) = self.view_mut(view).move_lists(redo);
        let Some(i) = from.iter().rposition(|m| m.revision == now) else { return self.undo(view, redo) };
        from.truncate(i + 1);
        let m = from.pop().expect("there is one");
        let selection = if redo { m.after.clone() } else { m.before.clone() };
        to.push(m);
        self.set_selection(view, selection);
        self.show_selection(view);
        true
    }

    /// Notes a command for soft undo.
    fn remember_move(&mut self, view: ViewId, name: &str, args: &Value, before: Selection) {
        if matches!(name, "undo" | "redo" | "redo_or_repeat" | "soft_undo" | "soft_redo") {
            return;
        }
        let (now, can_redo) = (self.buffer(view).revision, self.buffer(view).can_redo());
        let v = self.view_mut(view);
        // A move does not take away what can be redone.
        if can_redo || v.undone_moves.last().is_some_and(|m| m.revision == now) {
            return;
        }
        v.undone_moves.clear();
        let after = v.selection.clone();
        if let Some(m) = v.moves.last_mut()
            && m.revision == now
            && m.after == before
            && m.command == name
            && m.args == *args
        {
            m.after = after;
            return;
        }
        if v.moves.len() == 200 {
            v.moves.remove(0);
        }
        v.moves.push(Move { command: name.to_owned(), args: args.clone(), before, after, revision: now });
    }

    /// Scrolls to the last cursor.
    pub fn show_selection(&mut self, view: ViewId) {
        let (v, b) = self.both(view);
        let at = v.selection.last().b;
        v.show(&b.rope, at, false);
        self.redraw = true;
    }

    /// Replaces the whole text of an input or output.
    pub fn set_text(&mut self, view: ViewId, text: &str) {
        let b = self.buffer_mut(view);
        let (len, read_only) = (b.rope.len(), std::mem::take(&mut b.read_only));
        self.edit_all(view, &[(0..len, text.as_bytes().to_vec())]);
        self.buffer_mut(view).read_only = read_only;
        self.set_selection(view, Selection::single(Region::caret(text.len())));
    }

    pub fn text(&self, view: ViewId) -> String {
        let rope = &self.buffer(view).rope;
        rope.text(0..rope.len())
    }

    /// Text of a widget, or nothing if it was never shown.
    pub fn widget_text(&self, window: WindowId, name: &str) -> String {
        let view = self.window(window).and_then(|w| w.widgets.get(name));
        view.map_or_else(String::new, |v| self.text(*v))
    }

    // Highlighting

    /// Brings the visible lines of a view up to date if that is quick.
    pub fn highlight_visible(&mut self, view: ViewId, budget: Duration) {
        let (v, b) = self.both(view);
        let last = v.visible_range(&b.rope).end;
        b.highlighter.advance(&b.rope, b.rope.byte_to_line(last), budget);
    }

    /// Continues parsing on other threads, one per buffer.
    pub fn parse_in_background(&mut self) {
        for b in self.buffers.values_mut() {
            if self.parsing.contains(&b.id) {
                continue;
            }
            let Some(job) = b.highlighter.job(&b.rope) else { continue };
            let (id, handle) = (b.id, self.handle.clone());
            self.parsing.insert(id);
            std::thread::spawn(move || {
                crate::symbols::set_priority(true);
                let result = job.run(Duration::from_millis(60));
                handle.post(move |app| {
                    app.parsing.remove(&id);
                    if let Some(b) = app.buffers.get_mut(&id)
                        && b.highlighter.apply(result)
                    {
                        app.redraw = true;
                    }
                });
            });
        }
    }

    // Commands

    /// Runs a command wherever it applies: on the focused view, the window or
    /// the application.
    pub fn run(&mut self, name: &str, args: &Value) -> bool {
        let window = self.active_window;
        let view = self.focused_view();
        self.run_in(window, view, name, args)
    }

    /// Runs a command in a window. Without a view it is for the one that has
    /// the focus there.
    pub fn run_in(
        &mut self,
        window: Option<WindowId>,
        view: Option<ViewId>,
        name: &str,
        args: &Value,
    ) -> bool {
        let post = self.depth == 0;
        let before = std::mem::replace(&mut self.plugins.may_wait, post);
        let done = self.run_with(window, view, name, args, true, post);
        self.plugins.may_wait = before;
        done
    }

    /// Did the user give the command that runs now, and not another command?
    pub(crate) fn is_from_user(&self) -> bool {
        self.plugins.may_wait && self.depth == 1
    }

    /// Runs a command that a plugin gave to a window. Listeners hear of it.
    pub fn run_for_plugin(&mut self, window: WindowId, name: &str, args: &Value) -> bool {
        self.run_with(Some(window), None, name, args, true, true)
    }

    /// Runs a command that a plugin gave to a view. As in Sublime Text no
    /// listener hears of it, so that plugins can use what they listen to.
    pub fn run_quietly(
        &mut self,
        window: Option<WindowId>,
        view: Option<ViewId>,
        name: &str,
        args: &Value,
    ) -> bool {
        self.run_with(window, view, name, args, false, false)
    }

    fn run_with(
        &mut self,
        window: Option<WindowId>,
        view: Option<ViewId>,
        name: &str,
        args: &Value,
        rewrite: bool,
        post: bool,
    ) -> bool {
        if self.depth > 24 {
            self.log(format!("command {name} is nested too deeply"));
            return false;
        }
        self.depth += 1;
        let view = view.or_else(|| self.window(window?)?.focused_view());
        let (mut name, mut args) = (name.to_owned(), args.clone());
        let text = view.filter(|v| !self.is_page(*v));
        if rewrite && let Some((n, a)) = self.plugins_rewrite(text, &name, &args) {
            (name, args) = (n, a);
        }
        if self.macros.recording && self.depth == 1 && !name.contains("macro") {
            self.macros.steps.push((name.clone(), args.clone()));
        }
        let blank = || self.window(window?)?.widgets.get(BLANK).copied();
        let blank = if view.is_none() { blank() } else { None };
        let done = self.dispatch(window, view, &name, &args)
            || blank.is_some_and(|v| self.run_text(v, &name, &args));
        if !done {
            self.log(format!("unknown command: {name}"));
        }
        self.redraw = true;
        self.depth -= 1;
        if done && post {
            let view = view.filter(|v| !self.is_page(*v));
            self.emit(Event::PostCommand(view, name, args));
        }
        done
    }

    fn dispatch(&mut self, window: Option<WindowId>, view: Option<ViewId>, name: &str, args: &Value) -> bool {
        if let Some(page) = view.filter(|v| self.is_page(*v)) {
            let _ = crate::page::run(self, page, name, args)
                || window.is_some_and(|w| crate::cmd_window::run(self, w, view, name, args))
                || crate::cmd_app::run(self, name, args)
                || self.plugins_run(window, None, name, args);
            // Commands for text do nothing.
            return true;
        }
        if let Some(view) = view.filter(|v| self.views.contains_key(v)) {
            // Tabs get commands that inputs cannot handle.
            if self.run_text(view, name, args) {
                return true;
            }
        }
        if let Some(w) = window.filter(|w| self.window(*w).is_some())
            && crate::cmd_window::run(self, w, view, name, args)
        {
            return true;
        }
        crate::cmd_app::run(self, name, args) || self.plugins_run(window, view, name, args)
    }

    /// Runs a text command as one undo step.
    pub fn run_text(&mut self, view: ViewId, name: &str, args: &Value) -> bool {
        self.step(view, name, args, |app| {
            crate::cmd_text::run(app, view, name, args) || app.plugins_run_text(view, name, args)
        })
    }

    /// Makes whatever `f` does to the text one undo step, and tells everyone
    /// about the changes. Nothing happened if `f` returns `false`. Plugins hear
    /// once of a command and those that it runs, and as in Sublime Text not at
    /// all of a selection that one of them sets outside a command.
    pub fn step(&mut self, view: ViewId, name: &str, args: &Value, f: impl FnOnce(&mut App) -> bool) -> bool {
        let v = self.view(view);
        let before = v.selection.clone();
        let (count, buffer) = (self.buffer(view).change_count, v.buffer);
        let inner = self.buffer(view).is_in_step();
        self.buffer_mut(view).begin(name, args, &before);
        let done = f(self);
        let Some(v) = self.views.get(&view) else {
            if let Some(b) = self.buffers.get_mut(&buffer) {
                b.end(&before);
            }
            return done;
        };
        let after = v.selection.clone();
        self.buffer_mut(view).end(&after);
        if !done {
            return false;
        }
        let modified = self.buffer(view).change_count != count;
        let rope = self.rope(view);
        if modified {
            self.modified(view);
            if !inner {
                self.emit(Event::Modified(view));
            }
        }
        let moved = after != before;
        if moved && !inner && (modified || !name.is_empty()) {
            if !modified {
                self.remember_move(view, name, args, before);
            }
            self.emit(Event::SelectionModified(view));
        }
        self.view_mut(view).leave_made_lines(&rope);
        if modified || moved {
            crate::complete::after_command(self, view, name, modified);
            crate::quick::input_changed(self, view, modified);
            crate::cmd_find::input_changed(self, view, modified);
        }
        true
    }

    fn modified(&mut self, view: ViewId) {
        // Editing a preview keeps it.
        if let Some(w) = self.window_of(view).and_then(|w| self.window_mut(w))
            && let Some(g) = w.groups.iter_mut().find(|g| g.transient == Some(view))
        {
            g.transient = None;
            g.tabs.push(view);
        }
        let blank = |w: &&mut Window| w.widgets.get(BLANK) == Some(&view);
        if let Some(w) = self.windows.iter_mut().find(blank).map(|w| w.id) {
            self.add_tab(w, view, Default::default());
        }
    }

    /// Checks one condition of a key binding.
    pub fn hide_popup(&mut self) {
        if let Some(p) = self.popup.take() {
            if let Some(f) = p.on_hide {
                f(self);
            }
            self.redraw = true;
        }
    }

    pub fn check(&mut self, c: &Condition) -> bool {
        crate::context::check(self, c)
    }

    /// Focus moves to the text again.
    pub fn focus_tabs(&mut self, window: WindowId) {
        if let Some(w) = self.window_mut(window) {
            w.focus = Focus::Tabs;
        }
        self.redraw = true;
    }

    pub fn status(&mut self, window: Option<WindowId>, text: &str) {
        let front = self.active_window.or(self.windows.first().map(|w| w.id));
        if let Some(w) = window.or(front).and_then(|w| self.window_mut(w)) {
            w.show_message(text);
        }
        self.redraw = true;
    }

    /// The view shown for a file, in any window.
    pub fn view_of_file(&self, path: &Path) -> Option<ViewId> {
        let lower = path.as_os_str().to_ascii_lowercase();
        let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        // The disk of a Mac does not tell letters of another case apart.
        let is_same = |f: &Path| {
            f == path
                || f.as_os_str().len() == lower.len()
                    && f.as_os_str().to_ascii_lowercase() == lower
                    && id(f).is_some_and(|x| Some(x) == id(path))
        };
        let shown =
            |v: &&View| !v.is_widget() && self.buffers[&v.buffer].file.as_deref().is_some_and(is_same);
        let mut found: Vec<ViewId> = self.views.values().filter(shown).map(|v| v.id).collect();
        found.sort_unstable();
        found.first().copied()
    }
}

pub const PLAIN_TEXT: &str = "Packages/Text/Plain text.tmLanguage";
