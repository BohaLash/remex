//! Projects, and sessions that bring everything back after a restart.

use crate::app::{App, Effect};
use crate::files::{OpenFlags, remember};
use crate::plugin::Event;
use crate::region::{Region, Selection};
use crate::sidebar::Folder;
use crate::view::ViewId;
use crate::window::{Focus, Group, Layout, WindowId};
use remex_config::{Map, Value, json};
use std::path::{Path, PathBuf};

/// Name of the file with the last session, in the local folder.
pub const SESSION: &str = "Session.remex_session";

/// Unsaved text up to this size is kept in the session.
const MAX_UNSAVED: usize = 32 << 20;

fn text_list(v: Option<&Value>) -> Vec<String> {
    v.map_or(&[][..], Value::items).iter().filter_map(|s| Some(s.as_str()?.to_owned())).collect()
}

fn paths(v: Option<&Value>) -> Vec<PathBuf> {
    text_list(v).into_iter().map(PathBuf::from).collect()
}

fn path_list(list: &[PathBuf]) -> Value {
    Value::Array(list.iter().map(|p| p.to_string_lossy().as_ref().into()).collect())
}

/// The project that a workspace of Sublime Text belongs to.
pub fn project_of(p: &Path) -> PathBuf {
    if p.extension().is_none_or(|e| e != "sublime-workspace") {
        return p.to_owned();
    }
    let data = std::fs::read_to_string(p).ok().and_then(|t| json::parse(&t).ok()).unwrap_or_default();
    match data.str("project").filter(|name| !name.is_empty()) {
        Some(name) => p.with_file_name(name),
        None => p.with_extension("sublime-project"),
    }
}

/// Where the first window of a session was.
pub fn first_frame(session: &Value) -> Option<[f64; 4]> {
    window_frame(session.get("windows")?.items().first()?)
}

fn window_frame(window: &Value) -> Option<[f64; 4]> {
    let frame: Vec<f64> = window.get("frame")?.items().iter().filter_map(Value::as_f64).collect();
    frame.try_into().ok()
}

impl App {
    pub fn open_project(&mut self, window: WindowId, path: &Path) {
        let Some(Value::Object(data)) = std::fs::read_to_string(path).ok().and_then(|t| json::parse(&t).ok())
        else {
            return self.status(Some(window), &format!("Unable to read {}", path.display()));
        };
        let base = path.parent();
        let folders = data.get("folders").map_or(&[][..], Value::items);
        let folders: Vec<Folder> = folders.iter().filter_map(|f| Folder::from_value(f, base)).collect();
        let Some(w) = self.window_mut(window) else { return };
        w.project = Some(data);
        w.project_file = Some(path.to_owned());
        w.side_bar.folders.clone_from(&folders);
        w.side_bar.open.clear();
        w.side_bar_visible = true;
        let filters = self.filters(window);
        if let Some(w) = self.window_mut(window) {
            folders.iter().for_each(|f| w.side_bar.expand(&f.path, &filters));
        }
        remember(&mut self.recent_projects, path, 30);
        self.project_changed(window);
    }

    pub fn project_changed(&mut self, window: WindowId) {
        let views: Vec<ViewId> = self.window(window).map_or(vec![], |w| w.tabs().collect());
        views.into_iter().for_each(|v| self.refresh_settings(v));
        self.folders_changed(window);
    }

    pub fn save_project(&mut self, window: WindowId, path: &Path) {
        let Some(w) = self.window_mut(window) else { return };
        let mut data = w.project.clone().unwrap_or_default();
        data.insert("folders", Value::Array(w.side_bar.folders.iter().map(Folder::to_value).collect()));
        let text = json::to_string_pretty(&Value::Object(data.clone())) + "\n";
        w.project = Some(data);
        w.project_file = Some(path.to_owned());
        if let Err(e) = std::fs::write(path, text) {
            self.status(Some(window), &format!("Unable to save the project: {e}"));
        }
        remember(&mut self.recent_projects, path, 30);
        self.effects.push(Effect::MenuChanged);
    }

    // Sessions

    fn view_state(&self, v: ViewId) -> Value {
        let (view, b) = (self.view(v), self.buffer(v));
        let mut m = Map::new();
        if let Some(f) = &b.file {
            m.insert("file", f.to_string_lossy().as_ref());
        }
        if !b.name.is_empty() {
            m.insert("name", b.name.as_str());
        }
        m.insert("syntax", b.syntax());
        let pair = |r: &Region| Value::Array(vec![Value::Int(r.a as i64), Value::Int(r.b as i64)]);
        m.insert("selection", Value::Array(view.selection.iter().take(1000).map(pair).collect()));
        m.insert(
            "scroll",
            Value::Array(vec![Value::Float(f64::from(view.scroll.0)), Value::Float(view.scroll.1)]),
        );
        m.insert("settings", Value::Object(view.settings.own().clone()));
        let folds = view.folds().iter().map(|f| pair(&Region::new(f.start, f.end)));
        m.insert("folds", Value::Array(folds.collect()));
        if let Some(marks) = view.regions.get("bookmarks") {
            m.insert("bookmarks", Value::Array(marks.regions.iter().map(pair).collect()));
        }
        // Unsaved text comes back too, so quitting never needs to ask.
        if (b.is_dirty() || b.file.is_none()) && !b.scratch && b.huge.is_none() && b.rope.len() <= MAX_UNSAVED
        {
            m.insert("text", b.rope.text(0..b.rope.len()));
            m.insert("encoding", b.encoding.name());
            m.insert("line_ending", b.line_ending.name());
        }
        Value::Object(m)
    }

    fn window_state(&self, w: WindowId) -> Value {
        let Some(w) = self.window(w) else { return Value::Null };
        let mut m = Map::new();
        let kept = |g: &Group| -> Vec<ViewId> {
            g.tabs.iter().copied().filter(|v| !self.buffer(*v).scratch).collect()
        };
        // Half of the window would be empty without a preview that was there.
        let is_lost = |g: &&Group| !g.tabs.is_empty() && kept(g).is_empty();
        let single = w.groups.len() == 2 && w.groups.iter().filter(is_lost).count() == 1;
        let used = w.groups.iter().filter(|g| !(single && is_lost(g)));
        let groups = used.map(|g| {
            let mut out = Map::new();
            let keep = kept(g);
            let active = g.active.and_then(|a| keep.iter().position(|v| *v == a));
            out.insert("views", Value::Array(keep.iter().map(|v| self.view_state(*v)).collect()));
            out.insert("active", active.map_or(0, |i| i as i64));
            Value::Object(out)
        });
        m.insert("groups", Value::Array(groups.collect()));
        m.insert("active_group", if single { 0 } else { w.active_group as i64 });
        m.insert("layout", if single { Layout::default().to_value() } else { w.layout.to_value() });
        m.insert("folders", Value::Array(w.side_bar.folders.iter().map(Folder::to_value).collect()));
        m.insert("open_folders", path_list(&w.side_bar.open.keys().cloned().collect::<Vec<_>>()));
        m.insert("side_bar_visible", w.side_bar_visible);
        m.insert("side_bar_width", f64::from(w.side_bar_width));
        m.insert("minimap_visible", w.minimap_visible);
        m.insert("status_bar_visible", w.status_bar_visible);
        m.insert("tabs_visible", w.tabs_visible);
        m.insert("panel_height", f64::from(w.panel_height));
        m.insert("build_system", w.build_system.as_str());
        if let Some(p) = &w.project_file {
            m.insert("project", p.to_string_lossy().as_ref());
        }
        if let Some(f) = w.frame {
            m.insert("frame", Value::Array(f.iter().map(|n| Value::Float(*n)).collect()));
        }
        // The Mac keeps these itself.
        for (k, on) in [("full_screen", w.full_screen), ("maximized", w.maximized)] {
            if on && cfg!(not(target_os = "macos")) {
                m.insert(k, true);
            }
        }
        Value::Object(m)
    }

    pub fn session(&self) -> Value {
        let mut m = Map::new();
        m.insert("version", 1);
        m.insert("windows", Value::Array(self.windows.iter().map(|w| self.window_state(w.id)).collect()));
        m.insert("recent_files", path_list(&self.recent_files));
        m.insert("recent_folders", path_list(&self.recent_folders));
        m.insert("recent_projects", path_list(&self.recent_projects));
        let mut histories = Map::new();
        for (k, list) in self.histories.iter().filter(|h| h.0 != "kill_ring") {
            histories.insert(k.as_str(), Value::Array(list.iter().map(|s| s.as_str().into()).collect()));
        }
        m.insert("histories", Value::Object(histories));
        let mut find = Map::new();
        for (k, on) in [
            ("regex", self.find.regex),
            ("case", self.find.case),
            ("word", self.find.word),
            ("wrap", self.find.wrap),
            ("highlight", self.find.highlight),
            ("preserve_case", self.find.preserve_case),
        ] {
            find.insert(k, on);
        }
        m.insert("find", Value::Object(find));
        Value::Object(m)
    }

    /// Has changes that a session cannot keep, or that are being saved?
    pub fn is_lost(&self, v: ViewId) -> bool {
        let b = self.buffer(v);
        b.saving.is_some() || b.is_dirty() && !b.scratch && (b.huge.is_some() || b.rope.len() > MAX_UNSAVED)
    }

    /// Saves the session some time after a change, in case of a crash.
    pub(crate) fn session_changed(&mut self) {
        if !self.keeps_session || std::mem::replace(&mut self.session_due, true) {
            return;
        }
        self.after(std::time::Duration::from_secs(10), |app| {
            app.session_due = false;
            drop(app.save_session());
        });
    }

    /// Writes the session without ever leaving half a file behind.
    pub fn save_session(&self) -> std::io::Result<()> {
        let dir = self.prefs.paths.local();
        std::fs::create_dir_all(&dir)?;
        let (file, temp) = (dir.join(SESSION), dir.join("Session.tmp"));
        std::fs::write(&temp, json::to_string(&self.session()))?;
        std::fs::rename(temp, file)
    }

    /// Opens the windows of the last session. Returns whether there were any.
    pub fn restore_session(&mut self) -> bool {
        let file = self.prefs.paths.local().join(SESSION);
        let v = std::fs::read_to_string(file).ok().and_then(|t| json::parse(&t).ok());
        v.is_some_and(|v| self.restore(&v))
    }

    pub fn restore(&mut self, v: &Value) -> bool {
        self.recent_files = paths(v.get("recent_files"));
        self.recent_folders = paths(v.get("recent_folders"));
        self.recent_projects = paths(v.get("recent_projects"));
        for (k, list) in v.get("histories").and_then(Value::as_object).iter().flat_map(|m| m.iter()) {
            self.histories.insert(k.to_owned(), text_list(Some(list)));
        }
        if let Some(f) = v.get("find") {
            let get = |k: &str, old: bool| f.bool(k).unwrap_or(old);
            self.find.regex = get("regex", false);
            self.find.case = get("case", false);
            self.find.word = get("word", false);
            self.find.wrap = get("wrap", true);
            self.find.highlight = get("highlight", true);
            self.find.preserve_case = get("preserve_case", false);
        }
        let windows = v.get("windows").map_or(&[][..], Value::items);
        windows.iter().for_each(|w| self.restore_window(w));
        !windows.is_empty()
    }

    fn restore_window(&mut self, v: &Value) {
        let id = self.new_window();
        let w = self.window_mut(id).expect("just created");
        w.frame = window_frame(v);
        if cfg!(not(target_os = "macos")) {
            w.full_screen = v.bool("full_screen").unwrap_or(false);
            w.maximized = v.bool("maximized").unwrap_or(false);
        }
        if let Some(l) = v.get("layout").and_then(Layout::from_value) {
            w.set_layout(l);
        }
        let num = |k: &str, old: f32| v.get(k).and_then(Value::as_f64).map_or(old, |n| n as f32);
        w.side_bar_visible = v.bool("side_bar_visible").unwrap_or(false);
        w.side_bar_width = num("side_bar_width", w.side_bar_width).clamp(60.0, 2000.0);
        w.panel_height = num("panel_height", w.panel_height).clamp(40.0, 4000.0);
        w.minimap_visible = v.bool("minimap_visible").unwrap_or(true);
        w.status_bar_visible = v.bool("status_bar_visible").unwrap_or(true);
        w.tabs_visible = v.bool("tabs_visible").unwrap_or(true);
        w.build_system = v.str("build_system").unwrap_or("").to_owned();
        let folders = v.get("folders").map_or(&[][..], Value::items);
        w.side_bar.folders = folders.iter().filter_map(|f| Folder::from_value(f, None)).collect();
        if let Some(p) = v.str("project").map(PathBuf::from) {
            let data = std::fs::read_to_string(&p).ok().and_then(|t| json::parse(&t).ok());
            w.project = data.and_then(Value::into_object);
            w.project_file = Some(p);
        }
        let filters = self.filters(id);
        let w = self.window_mut(id).expect("just created");
        for dir in paths(v.get("open_folders")).into_iter().filter(|d| d.is_dir()) {
            w.side_bar.expand(&dir, &filters);
        }
        let groups = v.get("groups").map_or(&[][..], Value::items);
        for (i, g) in groups.iter().enumerate() {
            let Some(w) = self.window_mut(id).filter(|w| i < w.groups.len()) else { break };
            w.active_group = i;
            let active = g.get("active").and_then(Value::as_i64).unwrap_or(0) as usize;
            let views: Vec<ViewId> = g
                .get("views")
                .map_or(&[][..], Value::items)
                .iter()
                .map(|v| self.restore_view(id, v))
                .collect();
            if let Some(w) = self.window_mut(id) {
                let v = views.get(active).or(views.first()).copied();
                w.groups[i].active = v;
                w.groups[i].selected = v.into_iter().collect();
            }
        }
        let group = v.get("active_group").and_then(Value::as_i64).unwrap_or(0) as usize;
        let w = self.window_mut(id).expect("just created");
        w.active_group = group.min(w.groups.len() - 1);
        w.focus = Focus::Tabs;
        self.index_folders(id);
    }

    fn restore_view(&mut self, window: WindowId, s: &Value) -> ViewId {
        let v = self.new_view(None, None);
        let file = s.str("file").map(PathBuf::from);
        let b = self.buffer_mut(v);
        b.file.clone_from(&file);
        b.name = s.str("name").unwrap_or("").to_owned();
        self.add_tab(window, v, OpenFlags { keep_focus: true, ..OpenFlags::default() });
        // Now, so that the text is laid out only once, and again below in case
        // the file says otherwise.
        if let Some(syntax) = s.str("syntax") {
            self.set_syntax(v, syntax);
        }
        if file.is_some() {
            self.load_file(v, None);
        }
        if let Some(text) = s.str("text") {
            let len = self.buffer(v).rope.len();
            let none = Selection::default();
            self.buffer_mut(v).begin("restore", &Value::Null, &none);
            self.edit(v, &[(0..len, text.as_bytes().to_vec())]);
            let b = self.buffer_mut(v);
            b.end(&none);
            if let Some(e) = s.str("encoding").and_then(remex_text::Encoding::from_name) {
                b.encoding = e;
            }
            if let Some(e) = s.str("line_ending").and_then(remex_text::LineEnding::from_name) {
                b.line_ending = e;
            }
            if text.is_empty() && file.is_none() {
                b.mark_saved();
            }
            // Plugins have heard of the file already, but not of this.
            if file.is_some() {
                self.emit(Event::Modified(v));
            }
        }
        if let Some(syntax) = s.str("syntax") {
            self.set_syntax(v, syntax);
        }
        if let Some(own) = s.get("settings").and_then(Value::as_object) {
            self.view_mut(v).settings.set_own(own.clone());
            self.view_setting_changed(v, "font_size");
        }
        let pairs = |k: &str| -> Vec<Region> {
            let list = s.get(k).map_or(&[][..], Value::items);
            let n = |v: &Value, i: usize| v.items().get(i).and_then(Value::as_i64).map(|n| n.max(0) as usize);
            list.iter().filter_map(|p| Some(Region::new(n(p, 0)?, n(p, 1)?))).collect()
        };
        let len = self.buffer(v).rope.len();
        let inside = |list: Vec<Region>| list.into_iter().filter(move |r| r.end() <= len);
        let marks: Vec<Region> = inside(pairs("bookmarks")).collect();
        if !marks.is_empty() {
            let here = self.view(v).selection.clone();
            for m in marks {
                self.select(v, vec![m]);
                self.run_text(v, "toggle_bookmark", &Value::Null);
            }
            self.set_selection(v, here);
        }
        let folds: Vec<_> = inside(pairs("folds")).map(|r| r.range()).collect();
        let (view, b) = self.both(v);
        view.fold(&b.rope, folds);
        self.select(v, pairs("selection"));
        let scroll: Vec<f64> =
            s.get("scroll").map_or(&[][..], Value::items).iter().filter_map(Value::as_f64).collect();
        if let [x, y] = scroll[..] {
            let view = self.view_mut(v);
            view.scroll = (x as f32, y);
            view.clamp_scroll();
            view.shown_y = view.scroll.1;
        }
        v
    }
}
