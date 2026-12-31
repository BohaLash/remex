//! Commands about windows, tabs, panels and the side bar.

use crate::app::{App, Effect, FileDialog};
use crate::files::OpenFlags;
use crate::quick::{self, Item};
use crate::region::Region;
use crate::symbols::Location;
use crate::view::ViewId;
use crate::window::{Focus, Layout, WindowId};
use remex_config::{Map, Value};
use std::path::{Path, PathBuf};

/// Paths a side bar or tab command is about.
fn target_paths(app: &App, w: WindowId, args: &Value) -> Vec<PathBuf> {
    let list = ["files", "paths", "dirs"].iter().find_map(|k| args.get(k));
    let mut out: Vec<PathBuf> =
        list.map_or(&[][..], Value::items).iter().filter_map(|p| Some(PathBuf::from(p.as_str()?))).collect();
    let window = app.window(w).expect("checked by the caller");
    if out.is_empty() && window.focus == Focus::SideBar {
        out.extend(window.side_bar.selected.clone());
    }
    if out.is_empty() {
        out.extend(window.active_view().and_then(|v| app.buffer(v).file.clone()));
    }
    out
}

/// Does a command of the editor make sense now?
pub(crate) fn is_enabled(app: &App, name: &str, args: &Value) -> bool {
    let Some((id, w)) = app.active_window.and_then(|w| Some((w, app.window(w)?))) else { return true };
    match name {
        "reveal_in_side_bar" => {
            let file = w.active_view().and_then(|v| app.buffer(v).file.as_ref());
            file.is_some_and(|f| w.side_bar.folder_of(f).is_some())
        }
        // The side bar adds what was clicked to an empty list.
        "copy_path" | "reveal_in_finder" | "open_containing_folder" => {
            args.get("paths").is_some() || !target_paths(app, id, args).is_empty()
        }
        "use_syntax_for_extension" => extension_and_syntax(app, id).is_some(),
        _ => true,
    }
}

/// The extension of the file in front, and the name of its syntax, unless files
/// with that extension have it anyway.
pub fn extension_and_syntax(app: &App, w: WindowId) -> Option<(String, String)> {
    let b = app.buffer(app.window(w)?.active_view()?);
    let file = b.file.as_ref()?;
    let ext = file.extension().or(file.file_name())?.to_str()?.to_owned();
    let set = &app.prefs.syntaxes;
    let now = set.by_path(b.syntax())?;
    set.by_file_name(&ext).is_none_or(|s| s.path != now.path).then(|| (ext, now.name.clone()))
}

/// Opens all files with the extension of this one with the same syntax from
/// now on. That is kept in the user's settings for the syntax.
fn use_syntax_for_extension(app: &mut App, w: WindowId) {
    let Some((ext, name)) = extension_and_syntax(app, w) else { return };
    let Some(view) = app.window(w).and_then(|x| x.active_view()) else { return };
    let syntax = app.buffer(view).syntax().to_owned();
    let set = app.prefs.syntaxes.clone();
    let own = set.by_path(&syntax).map(|s| s.file_stem());
    let stems: std::collections::BTreeSet<_> = set.syntaxes().iter().map(|s| s.file_stem()).collect();
    for stem in stems {
        let path = app.prefs.paths.user().join(format!("{stem}.sublime-settings"));
        let is_own = own == Some(stem);
        if (is_own || path.exists())
            && let Err(e) = set_extension(&path, &ext, is_own)
        {
            return app.status(Some(w), &format!("Unable to save {}: {e}", path.display()));
        }
    }
    app.reload_packages();
    let same = |f: &PathBuf| f.extension().or(f.file_name()).is_some_and(|e| e.eq_ignore_ascii_case(&ext));
    for v in app.views.keys().copied().collect::<Vec<_>>() {
        if app.buffer(v).file.as_ref().is_some_and(same) && app.buffer(v).syntax() != syntax {
            app.set_syntax(v, &syntax);
        }
    }
    app.status(Some(w), &format!("Files with .{ext} use {name} now"));
}

/// Adds an extension to the settings of a syntax, or removes it.
fn set_extension(path: &Path, ext: &str, on: bool) -> Result<(), String> {
    let old = if path.exists() {
        std::fs::read_to_string(path).map_err(|e| e.to_string())?
    } else {
        "{\n}\n".into()
    };
    let settings = remex_config::json::parse(&old).unwrap_or_default();
    let before = settings.get("extensions").map_or(&[][..], Value::items);
    let mut list = before.to_vec();
    list.retain(|e| !e.as_str().is_some_and(|e| e.eq_ignore_ascii_case(ext)));
    if on {
        list.push(ext.into());
    }
    if list == before {
        return Ok(());
    }
    let value = Value::Array(list);
    let new = remex_config::json::set_key(&old, "extensions", (!value.items().is_empty()).then_some(&value));
    let new = new.map_err(|e| e.to_string())?;
    path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| e.to_string())?;
    std::fs::write(path, new).map_err(|e| e.to_string())
}

fn tab_at(app: &App, w: WindowId, args: &Value) -> Option<ViewId> {
    let n = |k: &str| args.get(k).and_then(Value::as_i64).and_then(|n| usize::try_from(n).ok());
    let window = app.window(w)?;
    let group = n("group").unwrap_or(window.active_group);
    match n("index") {
        Some(i) => window.groups.get(group)?.tabs.get(i).copied(),
        None => window.active_view(),
    }
}

/// Commands of windows and of the application, sorted. Others change text.
pub const NAMES: &[&str] = &[
    "auto_complete_move",
    "build",
    "cancel_build",
    "chain",
    "clear_recent_files",
    "clear_recent_projects_and_workspaces",
    "clone_file",
    "close",
    "close_all",
    "close_by_index",
    "close_deleted_files",
    "close_file",
    "close_folder_list",
    "close_others_by_index",
    "close_pane",
    "close_project",
    "close_selected",
    "close_to_right_by_index",
    "close_transient",
    "close_unmodified",
    "close_unmodified_to_right_by_index",
    "close_unselected",
    "close_window",
    "close_workspace",
    "commit_view_stack",
    "console_enter",
    "context_menu",
    "copy_path",
    "copy_path_sidebar",
    "decrease_font_size",
    "delete_file",
    "delete_folder",
    "echo",
    "edit_settings",
    "edit_syntax_settings",
    "exec",
    "exit",
    "find_in_folder",
    "focus_field",
    "focus_group",
    "focus_neighboring_group",
    "focus_side_bar",
    "force_reopen_as",
    "goto_definition",
    "goto_reference",
    "goto_symbol_in_project",
    "hide_overlay",
    "hide_panel",
    "hide_popup",
    "history",
    "import_from_sublime_text",
    "increase_font_size",
    "jump_back",
    "jump_forward",
    "move_selection",
    "move_to_group",
    "move_to_neighboring_group",
    "move_to_new_window",
    "new_file",
    "new_file_at",
    "new_folder",
    "new_pane",
    "new_window",
    "new_window_for_project",
    "next_result",
    "next_view",
    "next_view_in_stack",
    "noop",
    "open_containing_folder",
    "open_dir",
    "open_file",
    "open_file_settings",
    "open_in_browser",
    "open_folder",
    "open_project_file",
    "open_project_or_workspace",
    "open_recent_file",
    "open_recent_folder",
    "open_recent_project_or_workspace",
    "open_resource",
    "open_result",
    "open_url",
    "packages_install",
    "packages_install_from_disk",
    "packages_install_from_link",
    "packages_remove",
    "packages_update",
    "panel_enter",
    "paste_from_history",
    "prev_result",
    "prev_view",
    "prev_view_in_stack",
    "prompt_add_folder",
    "prompt_open",
    "prompt_open_file",
    "prompt_open_folder",
    "prompt_open_project_or_workspace",
    "prompt_save_as",
    "prompt_select_workspace",
    "prompt_switch_project_or_workspace",
    "refresh_folder_list",
    "reload_packages",
    "remove_folder",
    "rename_file",
    "rename_path",
    "reopen",
    "reopen_last_file",
    "reset_font_size",
    "reveal_in_finder",
    "reveal_in_side_bar",
    "revert",
    "save",
    "save_all",
    "save_macro",
    "save_project_and_workspace_as",
    "select",
    "select_by_index",
    "select_color_scheme",
    "select_dictionary",
    "select_last_tab",
    "select_syntax",
    "select_theme",
    "select_to_left",
    "select_to_right",
    "set_build_system",
    "set_file_type_menu",
    "set_layout",
    "set_user_setting",
    "show_menu",
    "show_overlay",
    "quick_panel",
    "show_panel",
    "show_scope_name",
    "switch_file",
    "toggle_distraction_free",
    "toggle_full_screen",
    "toggle_minimap",
    "toggle_record_macro",
    "toggle_side_bar",
    "toggle_status_bar",
    "toggle_tabs",
    "unselect_others",
    "unselect_to_left",
    "unselect_to_right",
    "use_syntax_for_extension",
    "view_resource",
];

/// Commands of plugins may rely on a file that is saved when they go on.
/// Where something new goes: into a folder, or beside a file.
fn target_folder(app: &App, w: WindowId, args: &Value) -> Option<PathBuf> {
    let path = target_paths(app, w, args).into_iter().next()?;
    Some(if path.is_dir() { path } else { path.parent()?.to_owned() })
}

fn save(app: &mut App, v: ViewId) {
    if app.is_from_user() {
        app.save_when_ready(v);
    } else {
        app.save(v);
    }
}

pub fn run(app: &mut App, w: WindowId, _view: Option<ViewId>, name: &str, args: &Value) -> bool {
    let Some(window) = app.window(w) else { return false };
    let active = window.active_view();
    let text = active.filter(|v| !app.is_page(*v));
    let flag = |k: &str| args.bool(k).unwrap_or(false);
    let int = |k: &str| args.get(k).and_then(Value::as_i64);
    let then = || Box::new(|_: &mut App| {});
    match name {
        "new_file" => drop(app.new_file(w)),
        // Plugins name folders and want a new tab, the side bar asks for a name.
        "new_file_at" if args.get("dirs").is_some() => {
            let dir = target_paths(app, w, args).into_iter().next().unwrap_or_default();
            let v = app.new_file(w);
            let dir = dir.to_string_lossy().into_owned();
            app.view_mut(v).settings.set("default_dir", dir.into());
        }
        "new_file_at" => {
            let Some(dir) = target_folder(app, w, args) else { return true };
            quick::input(
                app,
                w,
                "New file:",
                "",
                Box::new(move |app, name| {
                    let path = dir.join(name);
                    if let Some(parent) = path.parent() {
                        drop(std::fs::create_dir_all(parent));
                    }
                    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                        Ok(_) => drop(app.open_file(w, &path, OpenFlags::default())),
                        Err(e) => app.status(Some(w), &format!("Unable to create the file: {e}")),
                    }
                    refresh(app, w);
                }),
                None,
            );
        }
        "new_folder" => {
            let Some(dir) = target_folder(app, w, args) else { return true };
            quick::input(
                app,
                w,
                "New folder:",
                "",
                Box::new(move |app, name| {
                    if let Err(e) = std::fs::create_dir_all(dir.join(name)) {
                        app.status(Some(w), &format!("Unable to create the folder: {e}"));
                    }
                    refresh(app, w);
                }),
                None,
            );
        }
        "rename_path" | "rename_file" => {
            let Some(old) = target_paths(app, w, args).into_iter().next() else { return true };
            let file = old.file_name().unwrap_or_default().to_string_lossy().into_owned();
            quick::input(
                app,
                w,
                "New name:",
                &file,
                Box::new(move |app, name| {
                    let new = old.with_file_name(name);
                    if new == old {
                        return;
                    }
                    if new.exists() {
                        return app.status(Some(w), "A file with this name exists already");
                    }
                    app.rename_file(w, old, new);
                }),
                None,
            );
        }
        "delete_file" | "delete_folder" => {
            let paths = target_paths(app, w, args);
            let Some(first) = paths.first() else { return true };
            let what =
                if paths.len() == 1 { first.display().to_string() } else { format!("{} files", paths.len()) };
            let done = move |app: &mut App, choice: usize| {
                if choice == 0 {
                    app.effects.extend(paths.into_iter().map(Effect::Trash));
                    app.after(std::time::Duration::from_millis(300), move |app| refresh(app, w));
                }
            };
            let buttons = vec!["Move to Trash".to_owned(), "Cancel".to_owned()];
            app.effects.push(Effect::Ask(format!("Move {what} to the trash?"), buttons, Box::new(done)));
        }
        "refresh_folder_list" => refresh(app, w),
        "remove_folder" => {
            let paths = target_paths(app, w, args);
            if let Some(window) = app.window_mut(w) {
                window.side_bar.folders.retain(|f| !paths.contains(&f.path));
            }
            app.folders_changed(w);
        }
        "close_folder_list" => {
            if let Some(window) = app.window_mut(w) {
                window.side_bar.folders.clear();
                window.side_bar.open.clear();
            }
            app.folders_changed(w);
        }
        "open_containing_folder" | "open_folder" | "reveal_in_finder" => {
            let paths = target_paths(app, w, args);
            app.effects.extend(paths.into_iter().next().map(Effect::Reveal));
        }
        "open_dir" => {
            let vars = crate::exec::variables(app, w);
            if let Some(d) = args.str("dir") {
                app.effects.push(Effect::Reveal(crate::exec::expand_text(d, &vars).into()));
            }
        }
        "copy_path" | "copy_path_sidebar" => {
            let text: Vec<String> =
                target_paths(app, w, args).iter().map(|p| p.display().to_string()).collect();
            app.platform.set_clipboard(&text.join("\n"));
        }
        "find_in_folder" => {
            let list: Vec<String> =
                target_paths(app, w, args).iter().map(|p| p.display().to_string()).collect();
            let mut m = Map::new();
            m.insert("where", list.join(", "));
            crate::cmd_find::show_panel(app, w, "find_in_files", &Value::Object(m));
        }
        "reveal_in_side_bar" => {
            let filters = app.filters(w);
            if let Some(path) = active.and_then(|v| app.buffer(v).file.clone())
                && let Some(window) = app.window_mut(w)
                && window.side_bar.reveal(&path, &filters)
            {
                window.side_bar_visible = true;
            }
        }
        "open_file" => {
            let vars = crate::exec::variables(app, w);
            let Some(file) = args.str("file").map(|f| crate::exec::expand_text(f, &vars)) else {
                return true;
            };
            if file.is_empty() {
                return true;
            }
            let path = PathBuf::from(&file);
            let is_new = !path.exists();
            let v = app.open_file(w, &path, OpenFlags::default());
            if let (true, Some(v), Some(text)) = (is_new, v, args.str("contents")) {
                crate::cmd_snippet::insert(app, v, text, vec![0..0], &Default::default());
            }
        }
        "open_resource" | "view_resource" => {
            if let Some(path) = args.str("path").or(args.str("resource")) {
                open_resource(app, w, path.strip_prefix("res://").unwrap_or(path));
            }
        }
        "import_from_sublime_text" => crate::import::ask(app, w, args),
        "edit_settings" => edit_settings(app, w, args),
        // Without a file these are the settings of the syntax.
        "edit_syntax_settings" | "open_file_settings" => edit_settings(app, w, &Value::Null),
        "open_in_browser" => {
            if let Some(f) = text.and_then(|v| app.buffer(v).file.clone()) {
                app.effects.push(Effect::OpenUrl(remex_config::file_url(&f)));
            }
        }
        "prompt_open" | "prompt_open_file" | "prompt_open_folder" | "prompt_add_folder" => {
            let (add, folders) = (name == "prompt_add_folder", name != "prompt_open_file");
            let directory = active.and_then(|v| app.buffer(v).file.as_ref()?.parent().map(Path::to_owned));
            let files = matches!(name, "prompt_open" | "prompt_open_file");
            let dialog = FileDialog::Open { folders, files, multiple: true, directory };
            app.effects.push(Effect::Dialog(
                w,
                dialog,
                Box::new(move |app, paths| app.open_paths(w, &paths, add)),
            ));
        }
        "save" => {
            if let Some(v) = text {
                if let Some(e) = args.str("encoding").and_then(remex_text::Encoding::from_name) {
                    app.set_encoding(v, e);
                }
                save(app, v);
            }
        }
        "prompt_save_as" => {
            if let Some(v) = text {
                app.save_as(v, |_, _| {});
            }
        }
        "save_all" => {
            for v in app.window(w).expect("checked above").tabs().collect::<Vec<_>>() {
                if app.buffer(v).is_dirty() && !app.buffer(v).scratch {
                    save(app, v);
                }
            }
        }
        "revert" => {
            if let Some(v) = active {
                app.revert(v);
            }
        }
        "force_reopen_as" | "reopen" => {
            let encoding = args.str("encoding").and_then(remex_text::Encoding::from_name);
            if let Some(v) = active {
                let again = move |app: &mut App| {
                    if app.views.contains_key(&v) {
                        app.load_file(v, encoding);
                    }
                };
                if !app.buffer(v).is_dirty() || app.buffer(v).file.is_none() {
                    again(app);
                    return true;
                }
                let name = app.buffer(v).display_name();
                let text = format!("Load {name} again and lose your changes?");
                let done = move |app: &mut App, choice: usize| {
                    if choice == 0 {
                        again(app);
                    }
                };
                app.effects.push(Effect::Ask(text, vec!["Reload".into(), "Cancel".into()], Box::new(done)));
            }
        }
        "clone_file" => {
            if let Some(v) = text {
                let v = app.view_for(app.view(v).buffer, None);
                app.add_tab(w, v, OpenFlags::default());
            }
        }
        "close" | "close_file" => {
            if app.window(w).is_some_and(|x| x.focus == Focus::Panel && x.panel.is_some()) {
                hide_panel(app, w, true);
            } else if let Some(v) = active {
                app.close_views(vec![v], then());
            } else {
                app.close_window(w);
            }
        }
        "close_by_index" => {
            if let Some(v) = tab_at(app, w, args) {
                app.close_views(vec![v], then());
            }
        }
        "close_transient" => {
            if let Some(v) = app.window(w).and_then(|x| x.groups[x.active_group].transient) {
                app.close_views(vec![v], then());
            }
        }
        "close_others_by_index"
        | "close_to_right_by_index"
        | "close_selected"
        | "close_unselected"
        | "close_all"
        | "close_unmodified"
        | "close_unmodified_to_right_by_index"
        | "close_deleted_files" => {
            let Some(at) = tab_at(app, w, args) else { return true };
            let x = app.window(w).expect("checked above");
            let group = &x.groups[x.group_of(at).unwrap_or(x.active_group)];
            // The preview is the last one.
            let tabs: Vec<ViewId> = group.tabs.iter().chain(&group.transient).copied().collect();
            let i = tabs.iter().position(|v| *v == at).unwrap_or(0);
            let clean = |v: &ViewId| !app.buffer(*v).is_dirty();
            let deleted = |v: &ViewId| app.buffer(*v).file.as_ref().is_some_and(|f| !f.exists());
            let list: Vec<ViewId> = match name {
                "close_others_by_index" => tabs.iter().copied().filter(|v| *v != at).collect(),
                "close_to_right_by_index" => tabs[i..].iter().copied().skip(1).collect(),
                "close_selected" => group.selected.clone(),
                "close_unselected" => tabs.iter().copied().filter(|v| !group.selected.contains(v)).collect(),
                "close_unmodified" => x.tabs().filter(clean).collect(),
                "close_unmodified_to_right_by_index" => {
                    tabs[i..].iter().copied().skip(1).filter(clean).collect()
                }
                "close_deleted_files" => x.tabs().filter(deleted).collect(),
                _ => x.tabs().collect(),
            };
            app.close_views(list, then());
        }
        "close_window" => app.close_window(w),
        "reopen_last_file" => {
            if let Some((path, at)) = app.window_mut(w).and_then(|x| x.closed.pop())
                && let Some(v) = app.open_file(w, &path, OpenFlags::default())
            {
                app.select(v, vec![Region::caret(at)]);
                app.show_selection(v);
            }
        }
        "open_recent_file" | "open_recent_folder" | "open_recent_project_or_workspace" => {
            let list = match name {
                "open_recent_file" => &app.recent_files,
                "open_recent_folder" => &app.recent_folders,
                _ => &app.recent_projects,
            };
            if let Some(path) = list.get(int("index").unwrap_or(0) as usize).cloned() {
                app.open_paths(w, &[path], false);
            }
        }
        "switch_file" => switch_file(app, w, args),
        "next_view" | "prev_view" => cycle(app, w, name == "next_view", flag("extend")),
        "next_view_in_stack" | "prev_view_in_stack" => {
            if let Some(x) = app.window_mut(w) {
                let n = x.stack.len();
                if n > 1 {
                    x.stack_at = if name == "next_view_in_stack" {
                        (x.stack_at + 1) % n
                    } else {
                        (x.stack_at + n - 1) % n
                    };
                    let v = x.stack[x.stack_at];
                    // The order stays as it is until the keys are released.
                    if let Some(g) = x.group_of(v) {
                        x.active_group = g;
                        x.groups[g].active = Some(v);
                        x.groups[g].selected = vec![v];
                    }
                }
            }
        }
        "commit_view_stack" => {
            // This sorts them.
            if let Some(v) = active {
                app.activate(w, v);
            }
        }
        "select_by_index" => {
            if let Some(v) = tab_at(app, w, args) {
                app.activate(w, v);
            }
        }
        "select_last_tab" => {
            let x = app.window(w).expect("checked above");
            if let Some(v) = x.groups[x.active_group].tabs.last().copied() {
                app.activate(w, v);
            }
        }
        "unselect_others" | "unselect_to_left" | "unselect_to_right" | "select_to_left"
        | "select_to_right" => {
            let x = app.window_mut(w).expect("checked above");
            let g = &mut x.groups[x.active_group];
            let Some(a) = g.active else { return true };
            let Some(i) = g.tabs.iter().position(|t| *t == a) else { return true };
            let kept = |tabs: &[ViewId]| tabs.iter().copied().filter(|t| g.selected.contains(t)).collect();
            g.selected = match name {
                "unselect_others" => vec![a],
                "unselect_to_left" => kept(&g.tabs[i..]),
                "unselect_to_right" => kept(&g.tabs[..=i]),
                "select_to_left" => g.tabs[i.saturating_sub(1)..=i].to_vec(),
                _ => g.tabs[i..(i + 2).min(g.tabs.len())].to_vec(),
            };
            app.redraw = true;
        }
        "hide_popup" => app.hide_popup(),
        "focus_group" | "move_to_group" | "focus_neighboring_group" | "move_to_neighboring_group" => {
            let x = app.window_mut(w).expect("checked above");
            let n = x.groups.len();
            let forward = args.bool("forward").unwrap_or(true);
            let to = match int("group") {
                Some(g) => (g.max(0) as usize).min(n - 1),
                None if forward => (x.active_group + 1) % n,
                None => (x.active_group + n - 1) % n,
            };
            if let Some(v) = active.filter(|_| name.starts_with("move")) {
                move_view(app, w, v, to);
            } else {
                x.active_group = to;
                x.focus = Focus::Tabs;
            }
        }
        "move_to_new_window" => {
            let alone = app.window(w).is_some_and(|w| w.has_only_a_tab());
            if let Some(v) = active.filter(|_| !alone) {
                app.move_tab_to_new_window(v, None);
            }
        }
        "set_layout" => {
            if let Some(l) = Layout::from_value(args) {
                app.window_mut(w).expect("checked above").set_layout(l);
            }
        }
        "new_pane" => {
            let x = app.window_mut(w).expect("checked above");
            let n = x.groups.len() + 1;
            let from = x.active_group;
            x.set_layout(columns(n));
            if let Some(v) = active {
                if args.bool("move").unwrap_or(true) {
                    move_view(app, w, v, n - 1);
                } else if text.is_some() {
                    let v = app.view_for(app.view(v).buffer, None);
                    app.window_mut(w).expect("checked above").active_group = n - 1;
                    app.add_tab(w, v, OpenFlags::default());
                }
            }
            let _ = from;
        }
        "close_pane" => {
            let x = app.window_mut(w).expect("checked above");
            let n = x.groups.len();
            if n > 1 {
                // The tabs of the closed pane move to its neighbour.
                let g = x.groups.remove(x.active_group);
                x.active_group = x.active_group.saturating_sub(1);
                let to = &mut x.groups[x.active_group];
                to.tabs.extend(g.tabs.into_iter().chain(g.transient));
                to.active = to.active.or(g.active);
                x.set_layout(columns(n - 1));
            }
        }
        "focus_side_bar" => {
            if let Some(x) = app.window_mut(w) {
                x.side_bar_visible = true;
                x.focus = Focus::SideBar;
                x.side_bar.selected =
                    x.side_bar.selected.take().or_else(|| Some(x.side_bar.rows().first()?.path.clone()));
            }
        }
        "toggle_side_bar" => toggle(app, w, |x| &mut x.side_bar_visible),
        "toggle_minimap" => toggle(app, w, |x| &mut x.minimap_visible),
        "toggle_status_bar" => toggle(app, w, |x| &mut x.status_bar_visible),
        "toggle_tabs" => toggle(app, w, |x| &mut x.tabs_visible),
        "toggle_distraction_free" => {
            let on = app.window(w).is_some_and(|x| !x.distraction_free);
            if app.window(w).is_some_and(|x| x.full_screen != on) {
                app.effects.push(Effect::FullScreen(w));
            }
            toggle(app, w, |x| &mut x.distraction_free);
        }
        "toggle_full_screen" => app.effects.push(Effect::FullScreen(w)),
        "minimize_window" => app.effects.push(Effect::Minimize(w)),
        "maximize_window" => app.effects.push(Effect::Maximize(w)),
        "bring_window_to_front" => {
            let id = args.get("id").and_then(Value::as_f64).map_or(w, |id| WindowId(id as u64));
            app.effects.push(Effect::BringToFront(id));
        }
        "about" => {
            let text = format!(
                "Remex {}\n\nA small, fast text editor that works like Sublime Text.",
                env!("CARGO_PKG_VERSION"),
            );
            app.effects.push(Effect::Ask(text, vec!["OK".into()], Box::new(|_, _| {})));
        }
        "show_panel" => {
            let Some(panel) = args.str("panel").map(str::to_owned) else { return true };
            let shown = app.window(w).and_then(|x| x.panel.clone()).as_deref() == Some(&panel);
            if flag("toggle") && shown {
                hide_panel(app, w, true);
            } else if panel == "console" {
                show_console(app, w);
            } else if panel.starts_with("output.") {
                // Only what a plugin or a build made before.
                let x = app.window_mut(w).expect("checked above");
                if !x.widgets.contains_key(&panel) {
                    return true;
                }
                let input = panel.replacen("output.", "input.", 1);
                x.panel = Some(panel);
                if x.inputs.contains_key(&input) {
                    (x.panel_input, x.focus) = (input, Focus::Panel);
                }
            } else if matches!(&*panel, "find" | "replace" | "find_in_files" | "incremental_find") {
                crate::cmd_find::show_panel(app, w, &panel, args);
            }
        }
        "hide_panel" => hide_panel(app, w, flag("cancel")),
        "console_enter" => console_enter(app, w),
        "panel_enter" => panel_enter(app, w),
        "show_overlay" => match args.str("overlay").unwrap_or("goto") {
            "command_palette" => quick::show_commands(app, w, args.str("text").unwrap_or("")),
            _ => quick::show_goto(app, w, args.str("text").unwrap_or(""), flag("show_files")),
        },
        "quick_panel" => {
            let items = args.get("items").map_or(&[][..], Value::items);
            let named = items.iter().filter_map(|i| Some((quick::Item::new(i.str("caption")?), i.clone())));
            let (shown, commands): (Vec<_>, Vec<_>) = named.unzip();
            let run = move |app: &mut App, i: usize| {
                let c: &Value = &commands[i];
                if let Some(name) = c.str("command") {
                    app.run(name, c.get("args").unwrap_or(&Value::Null));
                }
            };
            quick::show(app, w, "", shown, Box::new(run));
        }
        "hide_overlay" => quick::close(app, w, true),
        "select" if app.window(w).is_some_and(|x| x.overlay.is_some()) => {
            quick::accept(app, w, flag("side_by_side") || flag("extend"));
        }
        "move_selection" => quick::select(app, w, int("by").unwrap_or(1) as isize),
        "auto_complete_move" => crate::complete::select(app, int("by").unwrap_or(1) as isize),
        "history" => {
            let input = window.panel_input.clone();
            let own = if input.starts_with("input.") { &input } else { "find" };
            history(app, w, args.str("name").unwrap_or(own), int("by").unwrap_or(1));
        }
        "focus_field" => {
            let x = app.window_mut(w).expect("checked above");
            let fields: &[&str] = match x.panel.as_deref() {
                Some("replace") => &["find", "replace"],
                Some("find_in_files") => &["find", "where", "replace"],
                _ => return true,
            };
            let panel = x.panel.clone().unwrap_or_default();
            let at = fields.iter().position(|f| x.panel_input == format!("{panel}:{f}")).unwrap_or(0) as i64;
            let to = (at + int("by").unwrap_or(1)).rem_euclid(fields.len() as i64) as usize;
            x.panel_input = format!("{panel}:{}", fields[to]);
            if let Some(v) = x.widgets.get(&x.panel_input).copied() {
                let end = app.buffer(v).rope.len();
                app.select(v, vec![Region::new(0, end)]);
            }
        }
        "build" => crate::exec::build(app, w, args),
        "exec" => crate::exec::exec(app, w, args),
        "cancel_build" => crate::exec::cancel(app, w),
        "set_build_system" => {
            if let Some(x) = app.window_mut(w) {
                x.build_system = args.str("file").unwrap_or("").to_owned();
                x.build_variant = None;
            }
            app.effects.push(Effect::MenuChanged);
        }
        "next_result" => crate::exec::go_result(app, w, true),
        "prev_result" => crate::exec::go_result(app, w, false),
        "open_result" => open_result(app, w),
        "goto_definition" => goto_symbol(app, w, args, true),
        "goto_reference" => goto_symbol(app, w, args, false),
        "goto_symbol_in_project" => symbols_in_project(app, w),
        "jump_back" => app.jump(w, true),
        "jump_forward" => app.jump(w, false),
        "paste_from_history" => {
            let list = app.clipboard_history.clone();
            let items = list.iter().map(|t| {
                Item::new(t.trim().lines().next().unwrap_or("").chars().take(120).collect::<String>())
            });
            let items = items.collect();
            let Some(v) = app.focused_view() else { return true };
            quick::show(
                app,
                w,
                "Paste from history",
                items,
                Box::new(move |app, i| {
                    if let (Some(text), true) = (list.get(i), app.views.contains_key(&v)) {
                        let mut m = Map::new();
                        m.insert("text", text.as_str());
                        app.run_text(v, "paste_text", &Value::Object(m));
                    }
                }),
            );
        }
        "show_scope_name" => {
            if let Some(v) = active {
                let at = app.view(v).selection.last().b;
                let scopes = remex_syntax::scope_string(app.buffer_mut(v).scope_at(at));
                app.status(Some(w), scopes.trim());
            }
        }
        "set_file_type_menu" | "select_syntax" => quick::show_commands(app, w, "Set Syntax: "),
        "use_syntax_for_extension" => use_syntax_for_extension(app, w),
        "select_color_scheme" => select_resource(app, w, "color_scheme"),
        "select_theme" => select_resource(app, w, "theme"),
        "select_dictionary" => crate::spell::select_dictionary(app, w),
        "show_menu" => {
            let menu = args.str("menu").unwrap_or("Context").to_owned();
            app.effects.push(Effect::ContextMenu(w, menu));
        }
        "context_menu" => app.effects.push(Effect::ContextMenu(w, "Context".into())),
        "prompt_open_project_or_workspace" => {
            let dialog = FileDialog::Open { folders: false, files: true, multiple: false, directory: None };
            app.effects.push(Effect::Dialog(
                w,
                dialog,
                Box::new(move |app, paths| app.open_paths(w, &paths, false)),
            ));
        }
        "prompt_select_workspace" | "prompt_switch_project_or_workspace" => {
            let list = app.recent_projects.clone();
            let items = list.iter().map(|p| {
                let mut item = Item::new(p.file_stem().unwrap_or_default().to_string_lossy());
                item.details = p.display().to_string();
                item
            });
            let items = items.collect();
            quick::show(
                app,
                w,
                "Switch project",
                items,
                Box::new(move |app, i| app.open_project(w, &list[i])),
            );
        }
        "save_project_and_workspace_as" => {
            let x = app.window(w).expect("checked above");
            let first = x.side_bar.folders.first();
            let directory = first.map(|f| f.path.clone());
            let name = first.map_or("untitled".into(), |f| f.display_name()) + ".sublime-project";
            app.effects.push(Effect::Dialog(
                w,
                FileDialog::Save { directory, name },
                Box::new(move |app, paths| {
                    if let Some(p) = paths.first() {
                        app.save_project(w, &p.with_extension("sublime-project"));
                    }
                }),
            ));
        }
        "open_project_or_workspace" => {
            let Some(file) = args.str("file").map(PathBuf::from) else { return true };
            // A window that is in use is left as it is.
            let used = app.window(w).is_some_and(|x| x.project_file.is_some() || x.tabs().next().is_some());
            let new = args.bool("new_window").unwrap_or(used);
            let to = if new { app.new_window() } else { w };
            let file = crate::project::project_of(&file);
            app.open_project(to, &file);
        }
        "new_window_for_project" => {
            let project = app.window(w).and_then(|x| x.project_file.clone());
            let folders = app.window(w).map_or(vec![], |x| x.side_bar.folders.clone());
            let new = app.new_window();
            match (project, app.window_mut(new)) {
                (Some(p), _) => app.open_project(new, &p),
                (None, Some(x)) => {
                    x.side_bar_visible |= !folders.is_empty();
                    x.side_bar.folders = folders;
                    app.project_changed(new);
                }
                _ => {}
            }
        }
        "open_project_file" => {
            if let Some(p) = app.window(w).and_then(|x| x.project_file.clone()) {
                app.open_file(w, &p, OpenFlags::default());
            }
        }
        "close_workspace" | "close_project" => {
            let x = app.window_mut(w).expect("checked above");
            x.project_file = None;
            x.project = None;
            x.side_bar = Default::default();
            app.project_changed(w);
        }
        _ => return crate::cmd_find::run_window(app, w, name, args),
    }
    true
}

fn toggle(app: &mut App, w: WindowId, field: impl Fn(&mut crate::window::Window) -> &mut bool) {
    if let Some(x) = app.window_mut(w) {
        let f = field(x);
        *f = !*f;
    }
    app.effects.push(Effect::MenuChanged);
}

fn columns(n: usize) -> Layout {
    Layout {
        cols: (0..=n).map(|i| i as f32 / n as f32).collect(),
        rows: vec![0.0, 1.0],
        cells: (0..n).map(|i| [i, 0, i + 1, 1]).collect(),
    }
}

pub fn refresh(app: &mut App, w: WindowId) {
    let filters = app.filters(w);
    if let Some(x) = app.window_mut(w) {
        x.side_bar.refresh(&filters);
    }
    app.index_folders(w);
    app.redraw = true;
}

pub fn move_view(app: &mut App, w: WindowId, v: ViewId, group: usize) {
    let Some(x) = app.window_mut(w) else { return };
    x.remove_view(v, true);
    let group = group.min(x.groups.len() - 1);
    x.groups[group].tabs.push(v);
    app.activate(w, v);
}

pub fn hide_panel(app: &mut App, w: WindowId, cancel: bool) {
    // The input of a plugin counts as a panel.
    if app.window(w).and_then(|x| x.overlay.as_ref()).is_some_and(|o| o.kind_name() == "input") {
        return quick::close(app, w, cancel);
    }
    let Some(x) = app.window_mut(w) else { return };
    let panel = x.panel.take();
    x.focus = Focus::Tabs;
    let active = x.active_view();
    if let Some(v) = active {
        let anchor = app.view_mut(v).regions.remove("find_anchor");
        // Incremental find goes back to where it started.
        if let (true, Some("incremental_find"), Some(a)) = (cancel, panel.as_deref(), anchor) {
            app.select(v, a.regions);
            app.show_selection(v);
        }
    }
    app.redraw = true;
}

fn cycle(app: &mut App, w: WindowId, forward: bool, extend: bool) {
    let Some(x) = app.window_mut(w) else { return };
    let tabs: Vec<ViewId> = x.tabs().collect();
    let Some(i) = x.active_view().and_then(|a| tabs.iter().position(|v| *v == a)) else { return };
    let n = tabs.len();
    let next = tabs[if forward { (i + 1) % n } else { (i + n - 1) % n }];
    if extend && let Some(g) = x.group_of(next).filter(|g| *g == x.active_group) {
        let selected = &mut x.groups[g].selected;
        if !selected.contains(&next) {
            selected.push(next);
        }
    }
    app.activate(w, next);
}

fn switch_file(app: &mut App, w: WindowId, args: &Value) {
    let Some(path) = app.window(w).and_then(|x| x.active_view()).and_then(|v| app.buffer(v).file.clone())
    else {
        return;
    };
    let list: Vec<&str> =
        args.get("extensions").map_or(&[][..], Value::items).iter().filter_map(Value::as_str).collect();
    let ext = path.extension().unwrap_or_default().to_string_lossy().into_owned();
    let Some(i) = list.iter().position(|e| *e == ext) else { return };
    for k in 1..list.len() {
        let next = path.with_extension(list[(i + k) % list.len()]);
        if next.exists() {
            let side_by_side = args.bool("side_by_side").unwrap_or(false);
            app.open_file(w, &next, OpenFlags { side_by_side, ..OpenFlags::default() });
            return;
        }
    }
}

fn history(app: &mut App, w: WindowId, name: &str, by: i64) {
    let Some(v) = app.window(w).and_then(|x| x.focused_view()) else { return };
    let Some(list) = app.histories.get(name).cloned() else { return };
    let text = app.text(v);
    let at = list.iter().position(|t| *t == text).map_or(-1, |i| i as i64);
    let to = at + by;
    let next =
        if to < 0 { String::new() } else { list[(to as usize).min(list.len().saturating_sub(1))].clone() };
    app.set_text(v, &next);
    crate::cmd_find::input_changed(app, v, true);
}

// Console

fn show_console(app: &mut App, w: WindowId) {
    let out = app.widget(w, "console");
    let text = app.console.join("\n");
    app.set_text(out, &text);
    app.buffer_mut(out).read_only = true;
    app.widget(w, "console:input");
    if let Some(x) = app.window_mut(w) {
        x.panel = Some("console".into());
        x.panel_input = "console:input".into();
        x.focus = Focus::Panel;
    }
    let (view, b) = app.both(out);
    view.show(&b.rope, b.rope.len(), false);
}

/// Shows new lines in consoles that are open.
pub fn console_changed(app: &mut App) {
    let open: Vec<ViewId> = (app.windows.iter())
        .filter(|x| x.panel.as_deref() == Some("console"))
        .filter_map(|x| x.widgets.get("console").copied())
        .collect();
    let Some(line) = app.console.last().cloned() else { return };
    for v in open {
        let empty = app.buffer(v).rope.is_empty();
        let mut m = Map::new();
        m.insert("characters", if empty { line.clone() } else { format!("\n{line}") });
        m.insert("force", true);
        m.insert("scroll_to_end", true);
        app.run_text(v, "append", &Value::Object(m));
    }
}

fn console_enter(app: &mut App, w: WindowId) {
    let v = app.widget(w, "console:input");
    let text = app.text(v);
    app.set_text(v, "");
    if text.trim().is_empty() {
        return;
    }
    crate::cmd_find::remember(app, "console", &text);
    app.log(format!(">>> {text}"));
    let mut m = Map::new();
    m.insert("code", text.as_str());
    let args = Value::Object(m);
    if !app.plugins_run(Some(w), None, "eval", &args) {
        app.log("no plugin host is running");
    }
}

/// Hands the text of the input below an output to its plugin.
fn panel_enter(app: &mut App, w: WindowId) {
    let Some(x) = app.window(w) else { return };
    let name = x.panel_input.clone();
    let (Some(submit), Some(v)) = (x.inputs.get(&name).cloned(), x.widgets.get(&name).copied()) else {
        return;
    };
    let text = app.text(v);
    app.set_text(v, "");
    crate::cmd_find::remember(app, &name, &text);
    submit(app, text);
}

// Results and symbols

/// Opens the place that the current line of an output refers to.
fn open_result(app: &mut App, w: WindowId) {
    let Some(v) = app.window(w).and_then(|x| x.results_view).filter(|v| app.views.contains_key(v)) else {
        return;
    };
    let at = app.view(v).selection.first().b;
    let found = crate::exec::results(app, v).into_iter().find(|r| r.at.contains(at));
    if let Some(r) = found {
        crate::exec::go_to(app, w, v, &r);
    }
}

fn go_to_location(app: &mut App, w: WindowId, l: &Location, transient: bool, side: bool) {
    let at = Some((l.line, l.column));
    let flags =
        OpenFlags { at, transient, keep_focus: transient, side_by_side: side, ..OpenFlags::default() };
    app.open_file(w, &l.path, flags);
}

fn goto_symbol(app: &mut App, w: WindowId, args: &Value, definition: bool) {
    let Some(v) = app.window(w).and_then(|x| x.active_view()) else { return };
    let rope = app.rope(v);
    let name = args.str("symbol").map(str::to_owned).unwrap_or_else(|| {
        let r = app.view(v).selection.first();
        let word =
            if r.is_empty() { crate::motion::word_at(&rope, r.b, &app.view(v).options) } else { r.range() };
        rope.text(word)
    });
    let mut found = app.index.find(&name, definition);
    // Symbols of the open file count even if it is not part of a project.
    if definition
        && let Some(file) = app.buffer(v).file.clone()
        && !found.iter().any(|l| l.path == file)
    {
        let own = app.symbols(v).into_iter().filter(|s| s.1.kind.definition && s.1.name == name);
        found.extend(own.map(|(_, s)| Location {
            path: file.clone(),
            line: s.line + 1,
            column: s.start + 1,
            kind: crate::symbols::Kind::Ambiguous,
        }));
    }
    let side = args.bool("side_by_side").unwrap_or(false);
    match found.len() {
        0 => app.status(Some(w), &format!("Unable to find {name}")),
        1 => {
            app.add_jump(v);
            go_to_location(app, w, &found[0], false, side);
        }
        _ => {
            app.add_jump(v);
            pick_location(app, w, found, &name, side);
        }
    }
}

fn pick_location(app: &mut App, w: WindowId, found: Vec<Location>, title: &str, side: bool) {
    let base =
        app.window(w).and_then(|x| x.side_bar.folders.first()).map(|f| f.path.clone()).unwrap_or_default();
    let items = found.iter().map(|l| {
        let path = l.path.strip_prefix(&base).unwrap_or(&l.path);
        Item { kind: l.kind, ..Item::new(format!("{}:{}", path.display(), l.line)) }
    });
    let items = items.collect();
    let preview = found.clone();
    let watch =
        std::rc::Rc::new(move |app: &mut App, i: usize| go_to_location(app, w, &preview[i], true, false));
    let back = app.window(w).and_then(|x| x.active_view());
    let cancel = Box::new(move |app: &mut App| {
        if let Some(v) = back.filter(|v| app.views.contains_key(v)) {
            app.activate(w, v);
        }
    });
    let pick = Box::new(move |app: &mut App, i: usize| go_to_location(app, w, &found[i], false, side));
    quick::show_with(app, w, title, items, 0, pick, Some(watch), Some(cancel));
}

fn symbols_in_project(app: &mut App, w: WindowId) {
    let all: Vec<(String, Location)> =
        app.index.definitions().into_iter().map(|(n, l)| (n.to_owned(), l)).collect();
    if all.is_empty() {
        let text = if app.index.running > 0 { "Still indexing…" } else { "No symbols in this project" };
        return app.status(Some(w), text);
    }
    let items = all.iter().map(|(name, l)| Item {
        label: name.clone(),
        details: String::new(),
        annotation: l.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        kind: l.kind,
    });
    let items = items.collect();
    quick::show(
        app,
        w,
        "Goto symbol in project",
        items,
        Box::new(move |app, i| go_to_location(app, w, &all[i].1, false, false)),
    );
}

// Settings

fn open_resource(app: &mut App, w: WindowId, path: &str) -> Option<ViewId> {
    let (_, rest) = path.strip_prefix("Packages/")?.split_once('/')?;
    let package = &path["Packages/".len()..path.len() - rest.len() - 1];
    let on_disk = app.prefs.packages.dir(package).map(|d| d.join(rest)).filter(|p| p.exists());
    if let Some(p) = on_disk {
        return app.open_file(w, &p, OpenFlags::default());
    }
    let Some(text) = app.prefs.packages.read_text(path) else {
        app.status(Some(w), &format!("Not found: {path}"));
        return None;
    };
    let v = app.new_file(w);
    app.set_text(v, &text);
    let b = app.buffer_mut(v);
    b.name = rest.rsplit('/').next().unwrap_or(rest).to_owned();
    (b.scratch, b.read_only) = (true, true);
    b.mark_saved();
    let name = b.name.clone();
    if let Some(s) = app.prefs.syntaxes.detect(Some(&name), "").map(|s| s.path.clone()) {
        app.set_syntax(v, &s);
    }
    app.select(v, vec![Region::caret(0)]);
    app.view_mut(v).scroll = (0.0, 0.0);
    Some(v)
}

/// A window that shows these settings already, and the view with the user's.
fn open_settings(app: &App, base: Option<&str>, user: &Path) -> Option<(WindowId, ViewId)> {
    let name = base?.rsplit('/').next();
    let is_base = |v: ViewId| app.buffer(v).title().rsplit('/').next() == name;
    app.windows.iter().find_map(|w| {
        let [left, right] = &w.groups[..] else { return None };
        let first = *right.tabs.first().filter(|_| left.tabs.first().is_some_and(|v| is_base(*v)))?;
        (app.buffer(first).file.as_deref() == Some(user)).then_some((w.id, first))
    })
}

/// Shows defaults on the left and the user's file on the right.
fn edit_settings(app: &mut App, w: WindowId, args: &Value) {
    let mut vars = crate::exec::variables(app, w);
    vars.push(("packages".into(), app.prefs.paths.packages().display().to_string()));
    let expand = |s: &str, vars: &[(String, String)]| crate::exec::expand_text(s, vars);
    let base = args.str("base_file").map(|s| {
        expand(
            s,
            &[
                ("packages".into(), "Packages".into()),
                ("platform".into(), crate::keymap::platform_name().into()),
            ],
        )
    });
    let syntax_file = app.window(w).and_then(|x| x.active_view()).map(|v| {
        let s = app.buffer(v).syntax().rsplit('/').next().unwrap_or("").to_owned();
        s.rsplit_once('.').map_or(s.clone(), |p| p.0.to_owned()) + ".sublime-settings"
    });
    let user = match args.str("user_file") {
        Some(u) => PathBuf::from(expand(u, &vars)),
        None => {
            let name = base.as_deref().and_then(|b| b.rsplit('/').next()).map(str::to_owned).or(syntax_file);
            app.prefs.paths.user().join(name.unwrap_or("Preferences.sublime-settings".into()))
        }
    };
    if let Some((window, view)) = open_settings(app, base.as_deref(), &user) {
        app.activate(window, view);
        return app.effects.push(Effect::BringToFront(window));
    }
    let new = app.new_window();
    if let Some(x) = app.window_mut(new) {
        x.set_layout(columns(2));
        x.minimap_visible = false;
        x.active_group = 0;
    }
    if let Some(b) = &base {
        open_resource(app, new, b);
        // Most keys are only for one system.
        let own = b.strip_suffix(".sublime-keymap");
        let own = own.map(|n| format!("{n} ({}).sublime-keymap", crate::keymap::platform_name()));
        if let Some(own) = own.filter(|o| app.prefs.packages.contains(o)) {
            open_resource(app, new, &own);
        }
    }
    if let Some(x) = app.window_mut(new) {
        x.active_group = 1;
    }
    if let Some(parent) = user.parent() {
        drop(std::fs::create_dir_all(parent));
    }
    let exists = user.exists();
    if let Some(v) = app.open_file(new, &user, OpenFlags::default())
        && !exists
    {
        let text = args.str("default").unwrap_or("{\n\t$0\n}\n").to_owned();
        crate::cmd_snippet::insert(app, v, &text, vec![0..0], &Default::default());
        app.buffer_mut(v).mark_saved();
    }
}

/// Changes one key of the user's preferences, keeping comments and layout.
pub fn set_preference(app: &mut App, key: &str, value: Option<&Value>) {
    let path = app.prefs.paths.user().join("Preferences.sublime-settings");
    let old = std::fs::read_to_string(&path).unwrap_or_else(|_| "{\n}\n".into());
    match remex_config::json::set_key(&old, key, value) {
        Ok(new) => {
            let new_file = !path.exists();
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, new));
            if let Err(e) = written {
                return app.status(None, &format!("Unable to save preferences: {e}"));
            }
            if new_file {
                app.reload_packages();
            } else {
                app.reload_settings();
            }
        }
        Err(e) => app.status(None, &format!("Preferences have an error: {e}")),
    }
}

fn select_resource(app: &mut App, w: WindowId, key: &'static str) {
    let mut names: Vec<String> = Vec::new();
    let extensions: &[&str] =
        if key == "theme" { &["sublime-theme"] } else { &["sublime-color-scheme", "tmTheme"] };
    for e in extensions {
        names.extend(app.prefs.packages.with_extension(e));
    }
    // Schemes in subfolders of a package still have unique names mostly.
    let mut files: Vec<String> =
        names.iter().filter_map(|p| Some(p.rsplit('/').next()?.to_owned())).collect();
    files.sort_by_key(|n| n.to_lowercase());
    files.dedup();
    let global = app.prefs.global();
    let now = global.str(key).unwrap_or("").to_owned();
    files.insert(0, "auto".into());
    let selected = files.iter().position(|f| *f == now).unwrap_or(0);
    let items = files.iter().map(|f| Item::new(f.rsplit_once('.').map_or("Auto", |s| s.0))).collect();
    let preview = files.clone();
    let watch = std::rc::Rc::new(move |app: &mut App, i: usize| {
        if key == "color_scheme" {
            for v in app.window(w).map_or(vec![], |x| x.tabs().collect::<Vec<_>>()) {
                app.view_mut(v).settings.set(key, preview[i].as_str().into());
            }
            app.effects.push(Effect::ThemeChanged);
        }
    });
    let clear = move |app: &mut App| {
        for v in app.window(w).map_or(vec![], |x| x.tabs().collect::<Vec<_>>()) {
            app.view_mut(v).settings.erase(key);
        }
        app.effects.push(Effect::ThemeChanged);
    };
    let pick = Box::new(move |app: &mut App, i: usize| {
        clear(app);
        set_preference(app, key, Some(&files[i].as_str().into()));
    });
    let title = if key == "theme" { "Select theme" } else { "Select color scheme" };
    quick::show_with(app, w, title, items, selected, pick, Some(watch), Some(Box::new(clear)));
}
