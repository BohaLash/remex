//! How plugins take part, whatever language they are written in.

use crate::app::App;
use crate::buffer::BufferId;
use crate::keymap::Condition;
use crate::view::ViewId;
use crate::window::WindowId;
use remex_config::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    New(ViewId),
    Load(ViewId),
    Activated(ViewId),
    Deactivated(ViewId),
    /// A plugin may hold this back with [`App::hold_save`] if the user asked for it.
    PreSave(ViewId),
    PostSave(ViewId),
    PreClose(ViewId),
    Close(ViewId),
    Modified(ViewId),
    SelectionModified(ViewId),
    Hover(ViewId, usize, u8),
    NewWindow(WindowId),
    PreCloseWindow(WindowId),
    PostCommand(Option<ViewId>, String, Value),
    PackagesChanged,
    /// Files that were created, changed or deleted, also by other programs.
    /// Only if a plugin wants to know.
    FilesChanged(Rc<Vec<(PathBuf, &'static str)>>),
    /// The user gives a file or folder another name. A plugin may hold this back
    /// with [`App::hold_rename`].
    PreRename(u64, PathBuf, PathBuf),
    /// Another item of a plugin is selected in the list of completions.
    CompletionSelected(ViewId, String),
    /// Of one view, or of files.
    SettingsChanged(Option<ViewId>),
    Exit,
}

impl Event {
    /// Name of the callback in plugins.
    pub fn name(&self) -> &'static str {
        match self {
            Event::New(_) => "on_new",
            Event::Load(_) => "on_load",
            Event::Activated(_) => "on_activated",
            Event::Deactivated(_) => "on_deactivated",
            Event::PreSave(_) => "on_pre_save",
            Event::PostSave(_) => "on_post_save",
            Event::PreClose(_) => "on_pre_close",
            Event::Close(_) => "on_close",
            Event::Modified(_) => "on_modified",
            Event::SelectionModified(_) => "on_selection_modified",
            Event::Hover(..) => "on_hover",
            Event::NewWindow(_) => "on_new_window",
            Event::PreCloseWindow(_) => "on_pre_close_window",
            Event::PostCommand(..) => "on_post_command",
            Event::PackagesChanged => "on_packages_changed",
            Event::FilesChanged(_) => "on_files_changed",
            Event::PreRename(..) => "on_pre_rename",
            Event::CompletionSelected(..) => "on_completion_selected",
            Event::SettingsChanged(_) => "on_settings_changed",
            Event::Exit => "on_exit",
        }
    }

    pub fn view(&self) -> Option<ViewId> {
        match self {
            Event::New(v)
            | Event::Load(v)
            | Event::Activated(v)
            | Event::Deactivated(v)
            | Event::PreSave(v)
            | Event::PostSave(v)
            | Event::PreClose(v)
            | Event::Close(v)
            | Event::Modified(v)
            | Event::SelectionModified(v)
            | Event::CompletionSelected(v, _)
            | Event::Hover(v, ..) => Some(*v),
            Event::PostCommand(v, ..) | Event::SettingsChanged(v) => *v,
            _ => None,
        }
    }
}

/// Runs the plugins of one language. Methods may be entered again while a
/// plugin is running, since plugins run commands themselves.
pub trait PluginHost {
    fn run_text(&self, _: &mut App, _view: ViewId, _name: &str, _args: &Value) -> bool {
        false
    }
    fn run_window(&self, _: &mut App, _window: Option<WindowId>, _name: &str, _args: &Value) -> bool {
        false
    }
    fn event(&self, _: &mut App, _event: &Event) {}
    fn query_context(&self, _: &mut App, _view: ViewId, _: &Condition) -> Option<bool> {
        None
    }
    /// Lets plugins replace a command before it runs.
    fn rewrite(&self, _: &mut App, _view: ViewId, _name: &str, _args: &Value) -> Option<(String, Value)> {
        None
    }
    /// Asks for completions, which may arrive later through
    /// [`crate::complete::add`].
    fn completions(&self, _: &mut App, _view: ViewId, _prefix: &str, _at: &[usize], _request: u64) {}
    fn is_enabled(&self, _: &mut App, _view: Option<ViewId>, _name: &str, _args: &Value) -> Option<bool> {
        None
    }
    /// The name of a command for a menu that has none for it.
    fn caption(&self, _: &mut App, _view: Option<ViewId>, _name: &str, _args: &Value) -> Option<String> {
        None
    }
    /// Says what is special about a command, for lists of commands.
    fn label(&self, _name: &str) -> Option<&'static str> {
        None
    }
    /// A file of a package was changed, added or removed.
    fn file_changed(&self, _: &mut App, _path: &str) {}
}

pub struct Rename {
    pub window: WindowId,
    pub old: PathBuf,
    pub new: PathBuf,
    pub held: bool,
}

/// A file that is saved once plugins have done what they want to do before.
pub struct HeldSave {
    pub view: ViewId,
    /// Plugins are still being told.
    pub asking: bool,
    /// Those that are not ready.
    pub by: Vec<u64>,
}

#[derive(Default)]
pub struct Plugins {
    pub hosts: Vec<Rc<dyn PluginHost>>,
    /// Shown in the status bar, such as a note about slow plugins.
    pub status: Option<String>,
    /// Buffers have to keep what changes, for [`crate::buffer::Buffer::take_changes`].
    pub wants_changes: bool,
    /// Plugins follow files on the disk.
    pub wants_files: bool,
    /// Renames by the user that have begun, and whether a plugin holds them back.
    pub renames: HashMap<u64, Rename>,
    /// Saves that the user asked for, and that wait for plugins.
    pub saves: HashMap<BufferId, HeldSave>,
    /// The command that runs came from the user, so it may take a while.
    pub may_wait: bool,
    /// What changed, during [`Event::Modified`].
    pub changes: Rc<Vec<Value>>,
}

impl App {
    fn hosts(&self) -> Vec<Rc<dyn PluginHost>> {
        self.plugins.hosts.clone()
    }

    pub fn emit(&mut self, event: Event) {
        if matches!(event, Event::Modified(_) | Event::Load(_) | Event::Close(_) | Event::New(_)) {
            self.session_changed();
        }
        // Plugins know documents as sheets, which have no view.
        if event.view().is_some_and(|v| self.is_page(v)) {
            return;
        }
        let changes = match event {
            Event::Modified(v) if self.plugins.wants_changes => self.buffer_mut(v).take_changes(),
            _ => vec![],
        };
        let changes = Rc::new(changes);
        for h in self.hosts() {
            // A plugin may change the text again.
            self.plugins.changes = changes.clone();
            h.event(self, &event);
        }
    }

    pub(crate) fn plugins_rewrite(
        &mut self,
        view: Option<ViewId>,
        name: &str,
        args: &Value,
    ) -> Option<(String, Value)> {
        let view = view?;
        self.hosts().iter().find_map(|h| h.rewrite(self, view, name, args))
    }

    pub(crate) fn plugins_run_text(&mut self, view: ViewId, name: &str, args: &Value) -> bool {
        self.hosts().iter().any(|h| h.run_text(self, view, name, args))
    }

    pub(crate) fn plugins_run(
        &mut self,
        window: Option<WindowId>,
        _view: Option<ViewId>,
        name: &str,
        args: &Value,
    ) -> bool {
        self.hosts().iter().any(|h| h.run_window(self, window, name, args))
    }

    pub fn command_label(&self, name: &str) -> Option<&'static str> {
        self.plugins.hosts.iter().find_map(|h| h.label(name))
    }

    /// Whether a command makes sense now. Commands without a plugin that
    /// knows better always do.
    pub fn is_enabled(&mut self, name: &str, args: &Value) -> bool {
        let view = self.view_for_plugins();
        let answer = self.hosts().iter().find_map(|h| h.is_enabled(self, view, name, args));
        answer.unwrap_or_else(|| crate::cmd_window::is_enabled(self, name, args))
    }

    /// What plugins call a command, for menus without a caption.
    pub fn caption(&mut self, name: &str, args: &Value) -> Option<String> {
        let view = self.view_for_plugins();
        self.hosts().iter().find_map(|h| h.caption(self, view, name, args)).filter(|c| !c.is_empty())
    }

    fn view_for_plugins(&self) -> Option<ViewId> {
        let view = self.active_window.and_then(|w| self.window(w)?.active_view());
        view.filter(|v| !self.is_page(*v))
    }

    pub(crate) fn plugins_context(&mut self, view: ViewId, c: &Condition) -> Option<bool> {
        self.hosts().iter().find_map(|h| h.query_context(self, view, c))
    }
}
