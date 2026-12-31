//! Reactions to files that other programs changed.

use crate::app::App;
use crate::cmd_window;
use crate::plugin::{Event, Rename};
use crate::window::WindowId;
use remex_text::source::Stamp;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// The system only tells that something happened to a file.
fn what_happened(path: &Path) -> &'static str {
    let Ok(data) = path.symlink_metadata() else { return "deleted" };
    let age = data.created().ok().and_then(|t| t.elapsed().ok());
    if age.is_some_and(|a| a < Duration::from_secs(3)) { "created" } else { "changed" }
}

impl App {
    /// The window started or stopped to get the keyboard input.
    /// The tab that was found with ctrl+tab becomes the last one used.
    pub fn control_released(&mut self, window: WindowId) {
        if self.window(window).is_some_and(|w| w.stack_at > 0) {
            self.run_in(Some(window), None, "commit_view_stack", &remex_config::Value::Null);
        }
    }

    pub fn window_focused(&mut self, window: WindowId, on: bool) {
        let view = self.window(window).and_then(|w| w.active_view());
        if on {
            self.active_window = Some(window);
            if let Some(v) = view {
                self.check_file(v);
                self.emit(Event::Activated(v));
            }
            return;
        }
        self.control_released(window);
        let views: Vec<_> = self.window(window).map_or(vec![], |w| w.tabs().collect());
        for v in views {
            let b = self.buffer(v);
            let wants = self.view(v).settings.bool("save_on_focus_lost", false);
            if wants && b.file.is_some() && b.is_dirty() {
                self.save(v);
            }
        }
        if let Some(v) = view {
            self.emit(Event::Deactivated(v));
        }
    }

    /// Folders whose changes matter: packages, open folders, and the folders
    /// of open files.
    pub fn watched(&self) -> BTreeSet<PathBuf> {
        let mut out: BTreeSet<_> = [self.prefs.paths.packages(), self.prefs.paths.installed()].into();
        out.extend(self.windows.iter().flat_map(|w| &w.side_bar.folders).map(|f| f.path.clone()));
        // Only of these all that is below them is watched on every system.
        let deep = out.clone();
        let projects = self.windows.iter().filter_map(|w| w.project_file.as_ref()?.parent());
        out.extend(projects.map(Path::to_owned));
        let files = self.buffers.values().filter_map(|b| b.file.as_ref()?.parent().map(Path::to_owned));
        let git = self.buffers.values().filter_map(|b| b.git.dir().map(Path::to_owned));
        let files: BTreeSet<PathBuf> = files.chain(git).collect();
        for dir in files {
            let above = if cfg!(target_os = "macos") { &out } else { &deep };
            if !above.iter().any(|d| dir.starts_with(d)) {
                out.insert(dir);
            }
        }
        out
    }

    /// Gives a file or folder another name, once plugins have done what they want
    /// to do before that.
    pub fn rename_file(&mut self, window: WindowId, old: PathBuf, new: PathBuf) {
        let id = self.next_id();
        let event = Event::PreRename(id, old.clone(), new.clone());
        self.plugins.renames.insert(id, Rename { window, old, new, held: false });
        self.emit(event);
        if self.plugins.renames.get(&id).is_some_and(|r| !r.held) {
            drop(self.finish_rename(id));
        }
    }

    /// The rename waits for [`App::finish_rename`]. Returns whether there is one.
    pub fn hold_rename(&mut self, id: u64) -> bool {
        self.plugins.renames.get_mut(&id).map(|r| r.held = true).is_some()
    }

    pub fn finish_rename(&mut self, id: u64) -> Result<(), String> {
        let Some(r) = self.plugins.renames.remove(&id) else { return Err("nothing is renamed".into()) };
        // Another one may have come there while a plugin was busy.
        let result = match r.new.symlink_metadata() {
            Ok(_) => Err("A file with this name exists already".to_owned()),
            Err(_) => std::fs::rename(&r.old, &r.new).map_err(|e| format!("Unable to rename: {e}")),
        };
        match &result {
            Ok(()) => {
                self.follow_file(&r.old, &r.new);
                cmd_window::refresh(self, r.window);
            }
            Err(e) => self.status(Some(r.window), e),
        }
        result
    }

    /// Something happened to these files or folders.
    pub fn files_changed(&mut self, paths: &[PathBuf]) {
        // Changes come with real paths, which differ for folders behind a link.
        let links: Vec<_> = (self.watched().into_iter())
            .filter_map(|d| Some((d.canonicalize().ok()?, d)))
            .filter(|(real, d)| real != d)
            .collect();
        let linked =
            |p: &PathBuf| links.iter().find_map(|(real, d)| Some(d.join(p.strip_prefix(real).ok()?)));
        let paths = &paths.iter().map(|p| linked(p).unwrap_or_else(|| p.clone())).collect::<Vec<_>>()[..];
        let changed: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let near = |p: &Path| changed.contains(p) || p.parent().is_some_and(|d| changed.contains(d));
        let open: Vec<_> = (self.views.iter())
            .filter(|(_, v)| self.buffers[&v.buffer].file.as_deref().is_some_and(near))
            .map(|(id, _)| *id)
            .collect();
        for v in open {
            if self.views.contains_key(&v) {
                self.check_file(v);
            }
        }
        self.git_changed(paths);
        if self.plugins.wants_files && !paths.is_empty() {
            let files = paths.iter().map(|p| (p.clone(), what_happened(p))).collect();
            self.emit(Event::FilesChanged(Rc::new(files)));
        }
        let packages = [self.prefs.paths.packages(), self.prefs.paths.installed()];
        for p in paths.iter().filter(|p| packages.iter().any(|d| p.starts_with(d))) {
            let now = Stamp::read(p).ok();
            // Files that were saved here are already known.
            if self.written.get(p.as_path()).is_some_and(|s| Some(*s) == now) {
                continue;
            }
            if p.starts_with(&packages[1]) || p.is_dir() && p.parent() == Some(&packages[0]) {
                self.reload_packages();
                self.emit(Event::PackagesChanged);
                break;
            }
            self.file_written(p);
        }
        for id in self.windows.iter().map(|w| w.id).collect::<Vec<_>>() {
            let Some(w) = self.window(id) else { continue };
            // Only what comes and goes changes the tree, not what is edited.
            let shown = |p: &&PathBuf| {
                let dir = p.parent().unwrap_or(p);
                let listed = w.side_bar.open.get(dir).map(|l| l.iter().any(|e| e.path == **p));
                listed.is_some_and(|l| l != p.exists()) || w.side_bar.open.contains_key(p.as_path())
            };
            if paths.iter().any(|p| shown(&p)) {
                cmd_window::refresh(self, id);
            } else if paths.iter().any(|p| w.side_bar.folder_of(p).is_some()) {
                self.index_folders(id);
            }
        }
    }
}
