//! Commands that need no window.

use crate::app::{App, Effect};
use crate::cmd_window::set_preference;
use crate::plugin::Event;
use crate::window::WindowId;
use remex_config::{Map, Value, json};
use std::path::PathBuf;

pub fn run(app: &mut App, name: &str, args: &Value) -> bool {
    match name {
        "new_window" => {
            app.new_window();
        }
        "exit" => app.quit(),
        "increase_font_size" | "decrease_font_size" | "reset_font_size" => {
            let now = app.prefs.global().float("font_size", 12.0);
            let step = if now >= 24.0 { 2.0 } else { 1.0 };
            let size = match name {
                "increase_font_size" => Some(now + step),
                "decrease_font_size" => Some((now - step).max(6.0)),
                _ => None,
            };
            set_preference(app, "font_size", size.map(Value::Float).as_ref());
        }
        "set_user_setting" => {
            if let Some(key) = args.str("setting") {
                set_preference(app, key, args.get("value"));
            }
        }
        "open_url" => app.effects.extend(args.str("url").map(|u| Effect::OpenUrl(u.to_owned()))),
        "echo" => app.log(json::to_string(args)),
        "chain" => {
            for c in args.get("commands").map_or(&[][..], Value::items) {
                // Either `{"command": …, "args": …}` or `[name, args]`.
                let (name, args) = match c {
                    Value::Array(a) => (a.first().and_then(Value::as_str), a.get(1)),
                    c => (c.str("command"), c.get("args")),
                };
                if let Some(n) = name {
                    app.run(n, args.unwrap_or(&Value::Null));
                }
            }
        }
        "toggle_record_macro" => {
            app.macros.recording ^= true;
            if app.macros.recording {
                app.macros.steps.clear();
            }
            // While it does, the status bar says so all the time.
            app.status(None, if app.macros.recording { "" } else { "Macro recorded" });
        }
        "save_macro" => save_macro(app),
        "clear_recent_files" => {
            app.recent_files.clear();
            app.recent_folders.clear();
        }
        "clear_recent_projects_and_workspaces" => app.recent_projects.clear(),
        "reload_packages" => app.reload_packages(),
        "noop" => {}
        _ => return false,
    }
    true
}

fn save_macro(app: &mut App) {
    let Some(w) = app.active_window else { return };
    let steps = app.macros.steps.iter().map(|(name, args)| {
        let mut m = Map::new();
        m.insert("command", name.as_str());
        m.insert("args", args.clone());
        Value::Object(m)
    });
    let text = json::to_string_pretty(&Value::Array(steps.collect()));
    let directory = Some(app.prefs.paths.user());
    let dialog = crate::app::FileDialog::Save { directory, name: "Untitled.sublime-macro".into() };
    app.effects.push(Effect::Dialog(
        w,
        dialog,
        Box::new(move |app, paths| {
            if let Some(p) = paths.first() {
                match std::fs::write(p, text) {
                    Ok(()) => app.file_written(p),
                    Err(e) => app.status(None, &format!("Unable to save the macro: {e}")),
                }
            }
        }),
    ));
}

impl App {
    /// Quits. With hot exit unsaved text is kept, otherwise it asks.
    pub fn quit(&mut self) {
        for id in self.plugins.saves.keys().copied().collect::<Vec<_>>() {
            self.release_save(id);
        }
        let hot =
            self.prefs.global().get("hot_exit").is_none_or(|v| v.truthy() && v.as_str() != Some("disabled"));
        if hot {
            // Very large texts are not copied to the session.
            let lost: Vec<_> =
                self.windows.iter().flat_map(|w| w.tabs()).filter(|v| self.is_lost(*v)).collect();
            if !lost.is_empty() {
                return self.close_views(lost, Box::new(App::quit));
            }
            if let Err(e) = self.save_session() {
                let text =
                    format!("The session could not be saved: {e}. Unsaved text will be lost if you quit.");
                let done = |app: &mut App, choice: usize| match choice {
                    0 => app.quit(),
                    1 => app.effects.push(Effect::Quit),
                    _ => {}
                };
                let buttons = ["Try Again", "Quit Anyway", "Cancel"].map(str::to_owned).to_vec();
                self.effects.push(Effect::Ask(text, buttons, Box::new(done)));
                return;
            }
            self.emit(Event::Exit);
            self.effects.push(Effect::Quit);
            return;
        }
        let views = self.windows.iter().flat_map(|w| w.tabs()).collect();
        self.close_views(
            views,
            Box::new(|app| {
                app.emit(Event::Exit);
                app.effects.push(Effect::Quit);
            }),
        );
    }

    /// Opens files and folders, as from a dialog or a drop.
    pub fn open_paths(&mut self, window: WindowId, paths: &[PathBuf], add: bool) {
        for p in paths {
            if p.is_dir() {
                let used = self.window(window).is_some_and(|w| !w.side_bar.folders.is_empty());
                let window = if used && !add { self.new_window() } else { window };
                self.add_folder(window, p);
            } else if p.extension().is_some_and(|e| e == "sublime-project") {
                self.open_project(window, p);
            } else {
                self.open_file(window, p, Default::default());
            }
        }
    }
}
