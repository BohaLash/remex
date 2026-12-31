mod common;
use common::{Test, app_in};
use remex_config::{Value, json, map};
use remex_editor::cmd_diff;
use remex_editor::files::OpenFlags;
use remex_editor::window::Focus;
use remex_editor::{Effect, Region};
use std::path::Path;

#[test]
fn files_are_saved_and_reloaded() {
    let mut t = Test::new("save");
    let path = t.file("a.py", "x = 1\r\ny = 2\r\n");
    let v = t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    assert_eq!(t.app.text(v), "x = 1\ny = 2\n");
    assert!(t.app.buffer(v).syntax().contains("Python"));
    t.type_("z");
    assert!(t.app.buffer(v).is_dirty());
    t.keys("primary+s");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "zx = 1\r\ny = 2\r\n");
    assert!(!t.app.buffer(v).is_dirty());
    t.keys("primary+z");
    assert!(t.app.buffer(v).is_dirty());
    t.keys("primary+shift+z");
    assert!(!t.app.buffer(v).is_dirty());
    // Another program changes the file.
    std::fs::write(&path, "new\n").unwrap();
    t.app.check_file(v);
    t.settle();
    assert_eq!(t.app.text(v), "new\n");
    assert!(!t.app.buffer(v).is_dirty());
}

#[test]
fn modifications_can_be_reverted() {
    let mut t = Test::new("diff");
    let path = t.file("a.txt", "a\nb\nc\nd\n");
    let v = t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    t.run("goto_line", r#"{"line": 3}"#);
    t.type_("X");
    assert_eq!(t.app.text(v), "a\nb\nXc\nd\n");
    assert_eq!(cmd_diff::hunks(&t.app, v).len(), 1);
    t.keys("primary+up ctrl+.");
    assert_eq!(t.app.buffer(v).rope.byte_to_line(t.app.view(v).selection.first().b), 2);
    t.run("revert_hunk", "");
    assert_eq!(t.app.text(v), "a\nb\nc\nd\n");
}

#[test]
fn changes_are_shown_with_their_old_lines() {
    let mut t = Test::new("inline-diff");
    let path = t.file("a.txt", "first\nlet a = one;\nsame\nb\nc\nd\n");
    let v = t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    t.app.edit(v, &[(0..6, b"".to_vec()), (14..17, b"two".to_vec()), (24..28, b"".to_vec())]);
    assert_eq!(t.app.text(v), "let a = two;\nsame\nd\n");
    let height = |t: &Test| t.app.view(v).content_height();
    let plain = height(&t);
    t.keys("primary+k primary+forward_slash");
    // The hunk at the cursor has two lines from before.
    let parts = |t: &Test| {
        let one = |s: &cmd_diff::Shown| (s.hunk.clone(), s.parts.clone(), t.app.view(v).change_top(s));
        t.app.view(v).changes().iter().map(one).collect::<Vec<_>>()
    };
    let shown = parts(&t);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!((shown[0].0.old.clone(), shown[0].0.new.clone()), (0..2, 0..1));
    let line = 20.0;
    assert_eq!((height(&t), shown[0].2), (plain + 2.0 * line, Some(line)));
    let old = &t.app.view(v).changes()[0].old;
    let words: Vec<_> = shown[0].1.0.iter().map(|r| old.text(r.clone())).collect();
    assert_eq!((words, &shown[0].1.1[..]), (vec!["first".to_owned(), "one".to_owned()], &[8..11][..]));
    // Changes follow what is typed, also of another place.
    t.run("select_all", "");
    t.run("toggle_inline_diff", "");
    assert_eq!((parts(&t).len(), height(&t)), (2, plain + 4.0 * line));
    t.app.edit(v, &[(0..0, b"new\n".to_vec())]);
    cmd_diff::refresh(&mut t.app, v);
    assert_eq!(parts(&t)[1].2, Some(5.0 * line));
    // All are shown, so all are hidden.
    t.run("toggle_inline_diff", "");
    assert_eq!((parts(&t).len(), height(&t)), (0, plain + line));
    // Lines missing at the top are above the first one.
    t.run("revert", "");
    t.settle();
    t.app.select(v, vec![Region::caret(0)]);
    t.keys("ctrl+shift+k");
    t.run("toggle_inline_diff", r#"{"prefer_hide": true}"#);
    assert_eq!(parts(&t)[0].2, Some(0.0));
    assert_eq!(t.app.view(v).row_top(0), line);
    t.run("undo", "");
    cmd_diff::refresh(&mut t.app, v);
    assert_eq!((parts(&t).len(), t.app.view(v).row_top(0)), (0, 0.0));
}

fn git(folder: &std::path::Path, args: &[&str]) {
    let command = std::process::Command::new("git")
        .current_dir(folder)
        .args(["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false"])
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .output();
    assert!(command.unwrap().status.success(), "{args:?}");
}

/// Missing objects would come from a server, with a program that the
/// repository names.
#[test]
fn opening_a_file_does_not_ask_a_server() {
    let mut t = Test::new("diff-lazy");
    let path = t.file("work/a.txt", "a\n");
    let root = path.parent().unwrap().to_owned();
    git(&root, &["init", "-q"]);
    git(&root, &["add", "."]);
    let marker = t.home.join("marker");
    for (key, value) in [
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.url", "ssh://localhost/x"),
        ("remote.origin.promisor", "true"),
        ("protocol.ssh.allow", "always"),
        ("core.sshCommand", &format!("touch '{}'; false", marker.display())),
    ] {
        git(&root, &["config", key, value]);
    }
    std::fs::remove_dir_all(root.join(".git/objects")).unwrap();
    std::fs::create_dir(root.join(".git/objects")).unwrap();
    let v = t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    assert!(t.until(|app| app.buffer(v).git.dir().is_some()), "Git was asked");
    assert!(!marker.exists());
}

#[test]
fn changes_since_git_got_a_file() {
    let mut t = Test::new("diff-git");
    let path = t.file("work/in/a.txt", "a\nb\nc\n");
    let root = path.ancestors().nth(2).unwrap().to_owned();
    git(&root, &["init", "-q"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "one"]);
    std::fs::write(&path, "a\nB\nc\n").unwrap();
    let v = t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    let count = |n: usize| move |app: &mut remex_editor::App| cmd_diff::hunks(app, v).len() == n;
    assert!(t.until(count(1)), "the file has a change that is not committed");
    // Saving does not make it part of Git.
    t.type_("X");
    t.run("save", "");
    assert_eq!(cmd_diff::hunks(&t.app, v)[0].new, 0..2);
    // Another program adds it.
    git(&root, &["add", "."]);
    t.app.files_changed(&[root.join(".git/index")]);
    assert!(t.until(count(0)));
    t.run("set_setting", r#"{"setting": "git_diff_target", "value": "head"}"#);
    assert!(t.until(count(1)), "compared with the last commit");
    git(&root, &["commit", "-qm", "two"]);
    t.app.files_changed(&[root.join(".git/HEAD")]);
    assert!(t.until(count(0)));
    // Files that Git does not know are compared with what was saved.
    let new = t.file("work/in/new.txt", "x\n");
    let v = t.app.open_file(t.w, &new, OpenFlags::default()).unwrap();
    t.type_("y");
    t.settle();
    assert_eq!(cmd_diff::hunks(&t.app, v).len(), 1);
    t.run("set_setting", r#"{"setting": "mini_diff", "value": "auto"}"#);
    assert_eq!(cmd_diff::hunks(&t.app, v).len(), 0, "only files of Git");
    // A second working copy keeps its data elsewhere.
    git(&root, &["worktree", "add", "-q", "../other"]);
    let there = root.with_file_name("other").join("in/a.txt");
    std::fs::write(&there, "XB\n").unwrap();
    let v = t.app.open_file(t.w, &there, OpenFlags::default()).unwrap();
    assert!(t.until(|app| cmd_diff::hunks(app, v).len() == 1));
    t.run("select_all", "");
    t.run("revert_hunk", "");
    assert_eq!(t.app.text(v), "Xa\nB\nc\n");
}

#[test]
fn finds_and_replaces() {
    let mut t = Test::new("find");
    let v = t.open("", "|one two one two\nOne\n");
    t.keys("primary+f");
    t.type_("one");
    t.keys("enter");
    assert_eq!(t.app.view(v).selection.to_vec(), [Region::new(8, 11)]);
    t.keys("enter enter");
    assert_eq!(t.app.view(v).selection.to_vec(), [Region::new(0, 3)], "wraps around");
    t.keys("primary+alt+c alt+enter");
    assert_eq!(t.app.view(v).selection.len(), 2);
    assert_eq!(t.app.window(t.w).unwrap().panel, None);
    t.run(
        "show_panel",
        r#"{"panel": "replace", "regex": true, "pattern": "(o)ne", "replace_pattern": "$1\\U$1x\\E"}"#,
    );
    t.keys("ctrl+alt+enter");
    assert_eq!(t.app.text(v), "oOX two oOX two\nOne\n");
    t.keys("primary+z");
    assert_eq!(t.app.text(v), "one two one two\nOne\n");
}

#[test]
fn incremental_find_returns_on_escape() {
    let mut t = Test::new("incremental");
    let v = t.open("", "a|b xy ab xy");
    t.keys("primary+i");
    t.type_("xy");
    assert_eq!(t.app.view(v).selection.to_vec(), [Region::new(3, 5)]);
    t.keys("escape");
    t.expect("a|b xy ab xy");
}

#[test]
fn goto_anything() {
    let mut t = Test::new("goto");
    t.file("p/src/main.rs", "fn main() {}\n\nstruct Point;\n");
    t.file("p/src/lib.rs", "pub fn other() {}\n");
    t.file("p/target/main.o", "x");
    t.file("p/.gitignore", "target/\n");
    let dir = t.home.join("p");
    t.app.add_folder(t.w, &dir);
    let w = t.w;
    assert!(t.until(|a| a.index.project_files.contains_key(&w)));
    t.keys("primary+p");
    t.type_("main@poi");
    t.keys("enter");
    assert!(t.app.window(t.w).unwrap().overlay.is_none());
    t.expect("fn main() {}\n\nstruct «Point»;\n");
    t.keys("primary+p");
    t.type_("lib:1");
    t.keys("escape");
    t.expect("fn main() {}\n\nstruct «Point»;\n");
    // The index knows both files.
    assert!(t.until(|a| a.index.running == 0 && a.index.len() >= 2));
    assert_eq!(t.app.index.find("other", true).len(), 1);
    t.run("goto_definition", r#"{"symbol": "other"}"#);
    t.expect("pub fn |other() {}\n");
    t.run("jump_back", "");
    t.expect("fn main() {}\n\nstruct «Point»;\n".replace(['«', '»'], "").replace("Point", "Point|").as_str());
}

#[test]
fn command_palette_runs_commands() {
    let mut t = Test::new("palette");
    t.open("", "«ab»");
    t.keys("primary+shift+p");
    t.type_("convupper");
    t.keys("enter");
    t.expect("«AB»");
    t.keys("primary+shift+p");
    t.type_("syntax: rust");
    t.keys("enter");
    let v = t.app.focused_view().unwrap();
    assert!(t.app.buffer(v).syntax().ends_with("Rust.sublime-syntax"));
}

#[test]
fn searches_files() {
    let mut t = Test::new("infiles");
    t.file("p/a.txt", "one\ntwo\nthree\nfour\nfive two\n");
    t.file("p/b/c.txt", "nothing\n");
    let dir = t.home.join("p");
    t.app.add_folder(t.w, &dir);
    t.keys("primary+shift+f");
    t.type_("two");
    t.keys("enter");
    let done = |a: &mut remex_editor::App| {
        let v = a.focused_view().unwrap();
        a.text(v).contains("2 matches")
    };
    assert!(t.until(done));
    let v = t.app.focused_view().unwrap();
    let text = t.app.text(v);
    assert!(text.contains("a.txt:\n"), "{text}");
    assert!(text.contains("    2: two\n"), "{text}");
    assert!(text.contains("    5: five two\n"), "{text}");
    t.keys("f4");
    t.expect("one\n|two\nthree\nfour\nfive two\n");
    t.keys("f4");
    t.expect("one\ntwo\nthree\nfour\n|five two\n");
}

#[test]
fn panes_and_tabs() {
    let mut t = Test::new("panes");
    let a = t.open("", "a");
    let b = t.open("", "b");
    let c = t.open("", "c");
    t.keys("primary+k primary+up");
    let win = |t: &Test| t.app.window(t.w).unwrap().groups.iter().map(|g| g.tabs.clone()).collect::<Vec<_>>();
    assert_eq!(win(&t), [vec![a, b], vec![c]]);
    t.keys("ctrl+1 ctrl+tab");
    t.keys("ctrl+1");
    assert_eq!(t.app.window(t.w).unwrap().active_group, 0);
    t.run("move_to_group", r#"{"group": 1}"#);
    assert_eq!(win(&t).iter().map(Vec::len).collect::<Vec<_>>(), [1, 2]);
    t.keys("primary+k primary+down");
    assert_eq!(win(&t).len(), 1);
    assert_eq!(win(&t)[0].len(), 3);
    t.app.activate(t.w, a);
    t.app.buffer_mut(a).mark_saved();
    t.keys("primary+w");
    assert!(!win(&t)[0].contains(&a));
}

#[test]
fn asks_before_closing_unsaved_tabs() {
    let mut t = Test::new("ask");
    let v = t.open("", "|");
    t.type_("x");
    t.keys("primary+w");
    let ask = t.app.effects.iter().position(|e| matches!(e, Effect::Ask(..))).expect("asks");
    let Effect::Ask(_, buttons, done) = t.app.effects.remove(ask) else { unreachable!() };
    assert_eq!(buttons.len(), 3);
    assert!(t.app.views.contains_key(&v));
    done(&mut t.app, 1);
    assert_eq!(t.app.views.contains_key(&v), buttons[1] == "Cancel");
}

#[test]
fn sessions_come_back() {
    let mut t = Test::new("session");
    let path = t.file("p/a.txt", "one\ntwo\n");
    let dir = t.home.join("p");
    t.app.add_folder(t.w, &dir);
    let v = t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    t.app.select(v, vec![Region::new(4, 7)]);
    t.open("Rust", "fn unsaved() {}|");
    t.type_("\n");
    t.app.save_session().unwrap();
    let mut other = app_in(&t.home);
    assert!(other.restore_session());
    let w = &other.windows[0];
    assert_eq!(w.side_bar.folders[0].path, dir);
    let tabs: Vec<_> = w.tabs().collect();
    assert_eq!(tabs.len(), 2);
    assert_eq!(other.view(tabs[0]).selection.to_vec(), [Region::new(4, 7)]);
    assert!(!other.buffer(tabs[0]).is_dirty());
    assert_eq!(other.text(tabs[1]), "fn unsaved() {}\n");
    assert!(other.buffer(tabs[1]).is_dirty());
    assert!(other.buffer(tabs[1]).syntax().contains("Rust"));
    assert_eq!(other.window(other.windows[0].id).unwrap().active_view(), Some(tabs[1]));
}

#[test]
fn sessions_leave_no_half_empty() {
    let mut t = Test::new("session-half");
    let path = t.file("a.txt", "one");
    t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    let groups = |t: &Test| {
        t.app.save_session().unwrap();
        let mut other = app_in(&t.home);
        assert!(other.restore_session());
        let w = &other.windows[0];
        assert_eq!(w.layout.cells.len(), w.groups.len());
        w.groups.iter().map(|g| g.tabs.len()).collect::<Vec<_>>()
    };
    // One that the user left empty stays.
    t.run("set_layout", r#"{"cols": [0, 0.5, 1], "rows": [0, 1], "cells": [[0, 0, 1, 1], [1, 0, 2, 1]]}"#);
    assert_eq!(groups(&t), [1, 0]);
    // One with nothing but what is not kept goes, whichever has the focus.
    t.app.window_mut(t.w).unwrap().active_group = 1;
    let v = t.open("", "preview");
    t.app.buffer_mut(v).scratch = true;
    assert_eq!(t.app.window(t.w).unwrap().groups[1].tabs, [v]);
    assert_eq!(groups(&t), [1]);
}

#[test]
fn settings_open_in_one_window() {
    let mut t = Test::new("settings-window");
    let args = r#"{"base_file": "${packages}/Default/Preferences.sublime-settings"}"#;
    t.run("edit_settings", args);
    assert_eq!(t.app.windows.len(), 2);
    let user = t.app.window(t.app.windows[1].id).unwrap().active_view();
    t.app.active_window = Some(t.w);
    t.run("edit_settings", args);
    assert_eq!(t.app.windows.len(), 2);
    let last = t.app.effects.last();
    assert!(matches!(last, Some(remex_editor::app::Effect::BringToFront(w)) if *w == t.app.windows[1].id));
    assert_eq!(t.app.window(t.app.windows[1].id).unwrap().active_view(), user);
    t.run("edit_settings", r#"{"base_file": "${packages}/Default/Other.sublime-settings"}"#);
    assert_eq!(t.app.windows.len(), 3);
}

#[cfg(unix)]
#[test]
fn builds_show_results() {
    let mut t = Test::new("build");
    let path = t.file("a.txt", "one\ntwo\n");
    t.app.open_file(t.w, &path, OpenFlags::default());
    let args = r#"{"shell_cmd": "echo \"$FILE:2:2: bad\"; echo \"$FILE:1:3: bad\"; exit 3", "env": {"FILE": "a.txt"},
        "file_regex": "^(.*?):(\\d+):(\\d+): (.*)", "working_dir": "DIR"}"#;
    let args = args.replace("DIR", t.home.to_str().unwrap());
    t.run("exec", &args);
    let w = t.w;
    let panel = |a: &mut remex_editor::App| a.widget_text(w, "output.exec");
    assert!(t.until(|a| panel(a).contains("Finished")), "{}", panel(&mut t.app));
    let end = panel(&mut t.app);
    for part in ["exit code 3]\n[shell_cmd: echo", "\n[dir: ", "\n[path: /"] {
        assert!(end.contains(part), "{end}");
    }
    // The caret of the output is at its end, or at the start as for plugins.
    let view = t.app.window(w).unwrap().results_view.unwrap();
    t.app.select(view, vec![Region::caret(0)]);
    for place in ["one\nt|wo\n", "on|e\ntwo\n", "one\nt|wo\n"] {
        t.keys("f4");
        t.expect(place);
    }
}

#[test]
fn huge_files_stay_on_disk() {
    let mut t = Test::new("huge");
    let line = "0123456789 abcdefghij klmnopqrst\n";
    let path = t.file("big.log", &line.repeat(100_000));
    t.file("Packages/User/Preferences.sublime-settings", r#"{"huge_file_size": 1000000}"#);
    t.app.reload_packages();
    let v = t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    t.app.view_mut(v).size = (800.0, 600.0);
    assert!(t.app.buffer(v).huge.is_some());
    assert!(t.until(|a| a.buffer(v).rope.line_count() == 100_001));
    t.run("move_to", r#"{"to": "eof"}"#);
    t.type_("end");
    t.app.go_to(v, 50_000, 1);
    t.type_("mid ");
    t.keys("primary+s");
    assert!(t.until(|a| !a.buffer(v).is_dirty()));
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.len(), line.len() * 100_000 + 7);
    assert!(text.ends_with("\nend"));
    assert!(text.lines().nth(49_999).unwrap().starts_with("mid 0123"));
    t.keys("primary+z primary+z primary+z");
    assert_eq!(t.app.buffer(v).rope.len(), line.len() * 100_000);
}

#[test]
fn settings_apply_in_layers() {
    let mut t = Test::new("settings");
    t.file("Packages/User/Preferences.sublime-settings", "{\n\t// Mine\n\t\"tab_size\": 3,\n}\n");
    t.file("Packages/User/Rust.sublime-settings", r#"{"tab_size": 5}"#);
    t.app.reload_packages();
    t.settle();
    let a = t.open("", "");
    let b = t.open("Rust", "");
    assert_eq!(t.app.view(a).options.tab_size, 3);
    assert_eq!(t.app.view(b).options.tab_size, 5);
    let size = t.app.view(a).settings.float("font_size", 0.0);
    t.run("increase_font_size", "");
    let file = std::fs::read_to_string(t.home.join("Packages/User/Preferences.sublime-settings")).unwrap();
    assert!(file.contains("// Mine") && file.contains(&format!("\"font_size\": {}", size + 1.0)), "{file}");
    assert_eq!(t.app.view(a).settings.float("font_size", 0.0), size + 1.0);
}

#[test]
fn side_bar_follows_keys() {
    let mut t = Test::new("sidebar");
    t.file("p/a.txt", "A\n");
    t.file("p/b.txt", "B\n");
    let dir = t.home.join("p");
    t.app.add_folder(t.w, &dir);
    t.keys("ctrl+0 down");
    assert_eq!(t.app.window(t.w).unwrap().focus, Focus::SideBar);
    let v = t.app.window(t.w).unwrap().active_view().unwrap();
    assert_eq!(t.app.text(v), "A\n");
    t.keys("down");
    let v = t.app.window(t.w).unwrap().active_view().unwrap();
    assert_eq!(t.app.text(v), "B\n");
    assert_eq!(t.app.window(t.w).unwrap().tabs().count(), 1, "previews replace each other");
    t.keys("enter");
    assert_eq!(t.app.window(t.w).unwrap().focus, Focus::Tabs);
}

/// Every command in the bundled menus, keys and palette exists.
#[test]
fn bundled_commands_exist() {
    let t = Test::new("commands");
    let source: String = ["src", "../legacy/src"]
        .iter()
        .flat_map(|dir| std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(dir)).unwrap())
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    fn visit(v: &Value, missing: &mut Vec<String>, source: &str) {
        if let Some(c) = v.str("command")
            && !c.starts_with('$')
            && !source.contains(&format!("\"{c}\""))
        {
            missing.push(c.to_owned());
        }
        v.items().iter().chain(v.get("children")).for_each(|v| visit(v, missing, source));
    }
    let mut missing = Vec::new();
    for ext in ["sublime-menu", "sublime-keymap", "sublime-commands", "sublime-macro"] {
        for f in
            t.app.prefs.packages.with_extension(ext).iter().filter(|f| f.starts_with("Packages/Default/"))
        {
            let text = t.app.prefs.packages.read_text(f).unwrap();
            visit(&json::parse(&text).unwrap_or_else(|e| panic!("{f}: {e}")), &mut missing, &source);
        }
    }
    missing.sort();
    missing.dedup();
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn composes_text() {
    let mut t = Test::new("compose");
    let v = t.open("", "a|b c|");
    t.app.compose(v, "k", 1..1);
    t.app.compose(v, "ka", 2..2);
    t.expect("aka|b cka|");
    assert_eq!(t.app.composing(v), Some(6..8));
    // The final text replaces what was composed.
    t.app.compose(v, "", 0..0);
    let w = t.w;
    t.app.type_text(w, "か");
    t.expect("aか|b cか|");
    assert_eq!(t.app.composing(v), None);
}

#[test]
fn follows_changes_on_disk() {
    let mut t = Test::new("disk");
    let file = t.file("p/a.txt", "one");
    let dir = t.home.join("p");
    t.app.open_paths(t.w, &[dir.clone(), file.clone()], true);
    t.settle();
    let v = t.app.focused_view().unwrap();
    std::fs::write(&file, "two two").unwrap();
    let new = t.file("p/b.txt", "");
    t.app.files_changed(&[file.clone(), new.clone()]);
    t.settle();
    assert_eq!(t.app.text(v), "two two");
    let rows = |t: &Test| t.app.window(t.w).unwrap().side_bar.rows().len();
    assert_eq!(rows(&t), 3);
    std::fs::remove_file(&new).unwrap();
    std::fs::remove_file(&file).unwrap();
    t.app.files_changed(&[file, new]);
    assert_eq!(rows(&t), 1);
    assert!(t.app.buffer(v).missing);
    assert!(t.app.watched().contains(&dir));
    // Preferences apply as soon as they are saved elsewhere.
    let user = t.home.join("Packages/User/Preferences.sublime-settings");
    std::fs::write(&user, r#"{"tab_size": 7}"#).unwrap();
    t.app.files_changed(&[user]);
    assert_eq!(t.app.view(v).options.tab_size, 7);
}

#[test]
#[cfg(unix)]
fn changes_behind_links_keep_the_caret() {
    let mut t = Test::new("links");
    let real = t.file("real/a.txt", "one\nx").canonicalize().unwrap();
    let link = t.home.join("link");
    std::os::unix::fs::symlink(real.parent().unwrap(), &link).unwrap();
    t.app.open_paths(t.w, &[link.clone(), link.join("a.txt")], true);
    t.settle();
    let v = t.app.focused_view().unwrap();
    t.app.select(v, vec![Region::caret(0), Region::caret(5)]);
    std::fs::write(&real, "two, longer\nx").unwrap();
    let new = real.with_file_name("b.txt");
    std::fs::write(&new, "").unwrap();
    t.app.files_changed(&[real, new]);
    t.settle();
    t.expect("|two, longer\nx|");
    assert_eq!(t.app.window(t.w).unwrap().side_bar.rows().len(), 3);
}

#[test]
fn asks_before_losing_huge_changes() {
    let mut t = Test::new("lost");
    std::fs::write(
        t.home.join("Packages/User/Preferences.sublime-settings"),
        r#"{"huge_file_size": 1048576}"#,
    )
    .unwrap();
    t.app.reload_packages();
    let file = t.file("big.txt", &"some line of text\n".repeat(100_000));
    t.app.open_file(t.w, &file, Default::default());
    t.settle();
    t.type_("x");
    t.app.effects.clear();
    t.app.quit();
    assert!(!t.app.effects.iter().any(|e| matches!(e, Effect::Quit)));
    let ask = t.app.effects.iter().position(|e| matches!(e, Effect::Ask(..))).expect("it asks");
    let Effect::Ask(_, buttons, done) = t.app.effects.remove(ask) else { unreachable!() };
    let discard = buttons.iter().position(|b| b.contains("Don") || b.contains("Discard")).unwrap();
    done(&mut t.app, discard);
    t.settle();
    assert!(t.app.effects.iter().any(|e| matches!(e, Effect::Quit)));
}

#[test]
fn saves_huge_files_in_the_background() {
    let mut t = Test::new("background");
    std::fs::write(
        t.home.join("Packages/User/Preferences.sublime-settings"),
        r#"{"huge_file_size": 1048576}"#,
    )
    .unwrap();
    t.app.reload_packages();
    let text = "some line of text\n".repeat(200_000);
    let file = t.file("big.txt", &text);
    let v = t.app.open_file(t.w, &file, Default::default()).unwrap();
    t.settle();
    t.type_("x");
    assert!(t.app.save(v));
    assert!(t.app.buffer(v).saving.is_some());
    // Later changes are not part of what is saved.
    t.type_("y");
    // Closing waits for the file, and then asks about the later change.
    t.app.effects.clear();
    t.app.close_views(vec![v], Box::new(|_| {}));
    assert!(t.app.effects.is_empty());
    let begin = std::time::Instant::now();
    while t.app.buffer(v).saving.is_some() {
        assert!(begin.elapsed().as_secs() < 20);
        t.settle();
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("x{text}"));
    assert!(t.app.buffer(v).is_dirty());
    assert!(t.app.effects.iter().any(|e| matches!(e, Effect::Ask(..))));
    // Undoing the later change leads back to what was saved.
    t.app.run("undo", &Value::Null);
    assert!(!t.app.buffer(v).is_dirty());
}

/// New files are activated, which plugins count on.
#[test]
fn opened_files_are_activated() {
    use remex_editor::plugin::{Event, PluginHost};
    #[derive(Default)]
    struct Log(std::cell::RefCell<Vec<&'static str>>);
    impl PluginHost for Log {
        fn event(&self, _: &mut remex_editor::App, event: &Event) {
            self.0.borrow_mut().push(event.name());
        }
    }
    let mut t = Test::new("activated");
    let log = std::rc::Rc::new(Log::default());
    t.app.plugins.hosts.push(log.clone());
    let (a, b) = (t.file("a.txt", "a"), t.file("b.txt", "b"));
    t.app.open_file(t.w, &a, Default::default());
    t.app.open_file(t.w, &b, Default::default());
    let tabs = |e: &&&str| ["on_activated", "on_deactivated"].contains(*e);
    let seen: Vec<&str> = log.0.borrow().iter().filter(tabs).copied().collect();
    assert_eq!(seen, ["on_activated", "on_deactivated", "on_activated"]);
}

#[test]
fn import_keeps_what_is_there() {
    let mut t = Test::new("import");
    t.file("st/Packages/User/Preferences.sublime-settings", "{\"tab_size\": 3}");
    t.file("st/Packages/User/mine.sublime-snippet", "theirs");
    t.file("st/Installed Packages/Some.sublime-package", "zip");
    let mine = t.file("Packages/User/mine.sublime-snippet", "mine");
    let args = map! { "folder" => t.home.join("st").display().to_string() };
    t.app.run("import_from_sublime_text", &args.into());
    let ask = t.app.effects.iter().position(|e| matches!(e, Effect::Ask(..))).unwrap();
    let Effect::Ask(_, _, done) = t.app.effects.remove(ask) else { unreachable!() };
    done(&mut t.app, 0);
    assert!(t.until(|app| app.prefs.global().int("tab_size", 4) == 3));
    assert_eq!(std::fs::read_to_string(mine).unwrap(), "mine");
    assert!(t.home.join("Installed Packages/Some.sublime-package").is_file());
}

#[test]
fn preferences_under_old_names() {
    let mut t = Test::new("old-names");
    t.file("Packages/Old/Base File.sublime-settings", "{\"old_plugin\": [1], \"tab_size\": 7}");
    t.file("Packages/Old/data/Global.sublime-settings", "{\"other\": 1}");
    t.app.reload_packages();
    let global = t.app.prefs.global();
    assert!(global.get("old_plugin").is_some());
    assert!(global.get("other").is_none());
    assert_eq!(global.int("tab_size", 0), 4, "the defaults win");
}

#[test]
fn smooth_scrolling_does_not_trail_behind() {
    let mut t = Test::new("smooth");
    let v = t.open("Rust", &format!("|{}", "line\n".repeat(5000)));
    let frames = |t: &mut Test| (1..100).find(|_| !t.app.view_mut(v).animate(1.0 / 60.0)).unwrap();
    t.app.view_mut(v).scroll.1 = 20.0;
    assert!(frames(&mut t) <= 4, "a line");
    t.app.view_mut(v).scroll.1 = 620.0;
    assert!((4..=11).contains(&frames(&mut t)), "a page");
    // The first frame after a rest counts as a long one, but is no jump.
    t.app.view_mut(v).scroll.1 = 1220.0;
    assert!(t.app.view_mut(v).animate(1.0 / 30.0), "a page after a rest");
    assert!(frames(&mut t) <= 10);
    for _ in 0..10 {
        let view = t.app.view_mut(v);
        view.scroll.1 += 600.0;
        view.animate(1.0 / 60.0);
        assert!(view.scroll.1 - view.shown_y <= 600.0);
    }
    assert!(frames(&mut t) <= 11, "after many pages");
}

#[test]
fn symbols_do_not_depend_on_when_the_metadata_arrives() {
    let mut t = Test::new("late-metadata");
    let text: String = (0..300).map(|i| format!("fn f{i}() {{}}\n")).collect();
    let v = t.open("Rust", &text);
    let names = |t: &mut Test| t.app.symbols(v).into_iter().map(|s| s.0).collect::<Vec<_>>();
    let want = names(&mut t);
    assert_eq!(want.len(), 300);
    let meta = t.app.prefs.metadata.clone();
    t.app.set_metadata(Default::default());
    assert!(names(&mut t).is_empty());
    let b = t.app.buffer_mut(v);
    assert!(b.highlighter.is_done(), "nothing is parsed again");
    t.app.set_metadata(meta);
    assert_eq!(names(&mut t), want);
}

#[test]
fn projects_get_windows() {
    let mut t = Test::new("project-windows");
    let file = t.file("p/a.sublime-project", r#"{"folders": [{"path": "."}]}"#);
    let space = t.file("p/a.sublime-workspace", "{}");
    let args =
        |f: &std::path::Path| json::parse(&format!(r#"{{"file": {:?}}}"#, f.display().to_string())).unwrap();
    // A window without tabs takes the project, others stay.
    t.app.run("open_project_or_workspace", &args(&space));
    assert_eq!(t.app.windows.len(), 1);
    assert_eq!(t.app.windows[0].project_file.as_ref(), Some(&file));
    t.app.run("new_window_for_project", &Value::Null);
    t.app.run("open_project_or_workspace", &args(&file));
    assert_eq!(t.app.windows.len(), 3);
    assert!(
        t.app.windows.iter().all(|w| w.project_file.as_ref() == Some(&file) && w.side_bar.folders.len() == 1)
    );
    t.app.run("close_project", &Value::Null);
    assert_eq!(t.app.windows.iter().filter(|w| w.project_file.is_none()).count(), 1);
}

#[test]
fn settings_of_the_platform_follow_those_of_their_package() {
    let mut t = Test::new("platform-settings");
    let os = remex_editor::keymap::platform_name();
    let files = [
        ("AAA/Zq", r#"{"a": 1, "b": 1, "c": 1, "d": 1}"#),
        (&format!("AAA/Zq ({os})"), r#"{"b": 2, "c": 2, "d": 2}"#),
        ("BBB/Zq", r#"{"c": 3}"#),
        ("User/Zq", r#"{"d": 4}"#),
        (&format!("User/Zq ({os})"), r#"{"a": 5}"#),
        (&format!("AAA/Zr ({os})"), r#"{"x": 6}"#),
    ];
    for (name, text) in files {
        t.file(&format!("Packages/{name}.sublime-settings"), text);
    }
    t.app.reload_packages();
    t.settle();
    let all = t.app.prefs.settings_file("Zq.sublime-settings");
    let get = |k: &str| all.get(k).and_then(|v| v.as_i64());
    assert_eq!(["a", "b", "c", "d"].map(get), [Some(1), Some(2), Some(3), Some(4)]);
    assert_eq!(t.app.prefs.settings_file("Zr.sublime-settings").len(), 1);
}

#[test]
#[cfg(target_os = "macos")]
fn a_file_is_open_once_whatever_the_case_of_its_name() {
    let mut t = Test::new("case");
    let w = t.app.windows[0].id;
    let path = t.home.join("Some.txt");
    std::fs::write(&path, "x").unwrap();
    let v = t.app.open_file(w, &path, Default::default());
    assert_eq!(t.app.open_file(w, &t.home.join("some.TXT"), Default::default()), v);
}

#[test]
fn syntaxes_have_several_names() {
    let mut t = Test::new("syntax-names");
    let v = t.open("", "x");
    for (name, found) in [
        ("Packages/Python/Python.tmLanguage", "Python/Python.sublime-syntax"),
        ("json.sublime-syntax", "JSON/JSON.sublime-syntax"),
        ("Packages/Python/python.sublime-syntax", "Python/Python.sublime-syntax"),
        ("scope:source.json", "JSON/JSON.sublime-syntax"),
        ("", "JSON/JSON.sublime-syntax"),
        ("Python.tmLanguage", "Text/Plain text.tmLanguage"),
        ("Packages/Text/Plain text.tmLanguage", "Text/Plain text.tmLanguage"),
    ] {
        t.app.set_syntax(v, name);
        assert_eq!(t.app.buffer(v).syntax(), format!("Packages/{found}"), "{name}");
    }
    // The setting does the same, and keeps what it was given.
    let name = "Packages/JavaScript/JavaScript.tmLanguage";
    t.app.view_mut(v).settings.set("syntax", name.into());
    t.app.view_setting_changed(v, "syntax");
    assert_eq!(t.app.buffer(v).syntax(), "Packages/JavaScript/JavaScript.sublime-syntax");
    assert_eq!(t.app.view(v).settings.get("syntax").and_then(|s| s.as_str()), Some(name));
}

#[test]
fn remembers_a_syntax_for_an_extension() {
    let mut t = Test::new("extension");
    let file = t.file("one.csv", "a,b\n");
    let v = t.app.open_file(t.w, &file, OpenFlags::default()).unwrap();
    let name = |t: &Test, v| t.app.buffer(v).syntax().rsplit('/').next().unwrap().to_owned();
    assert_eq!(name(&t, v), "CSV (Rainbow).sublime-syntax");
    let set = |t: &mut Test, name: &str| {
        t.run("set_file_type", &format!(r#"{{"syntax": "Packages/CSV/{name}.sublime-syntax"}}"#));
        t.run("use_syntax_for_extension", "");
        t.settle();
    };
    set(&mut t, "CSV");
    let file = t.file("two.CSV", "a,b\n");
    let v = t.app.open_file(t.w, &file, OpenFlags::default()).unwrap();
    assert_eq!(name(&t, v), "CSV.sublime-syntax");
    let own = |t: &Test, s: &str| {
        std::fs::read_to_string(t.home.join(format!("Packages/User/{s}.sublime-settings"))).unwrap()
    };
    assert!(own(&t, "CSV").contains("\"csv\""));
    // Another choice replaces the first, also for files that are open.
    set(&mut t, "CSV (Rainbow)");
    assert!(!own(&t, "CSV").contains("csv") && own(&t, "CSV (Rainbow)").contains("CSV"));
    assert!(t.app.views.keys().all(|v| name(&t, *v) == "CSV (Rainbow).sublime-syntax"));
}

/// Lines of a huge file are counted after it was opened.
#[test]
fn opens_huge_files_at_the_right_line() {
    let mut t = Test::new("huge-line");
    // Short lines first and long ones after, so that a guess is far off.
    let text = "a\n".repeat(400_000) + &"a much longer line than those before\n".repeat(60_000);
    let path = t.file("big.log", &text);
    t.file("Packages/User/Preferences.sublime-settings", r#"{"huge_file_size": 1000000}"#);
    t.app.reload_packages();
    for (line, found) in [(430_000, 430_000), (9_999_999, 460_001)] {
        let at = OpenFlags { at: Some((line, 1)), ..OpenFlags::default() };
        let v = t.app.open_file(t.w, &path, at).unwrap();
        t.app.view_mut(v).size = (800.0, 600.0);
        assert!(t.until(|a| a.buffer(v).rope.is_indexed()));
        t.settle();
        let caret = t.app.view(v).selection.first().b;
        assert_eq!(t.app.buffer(v).rope.byte_to_line(caret) + 1, found);
        t.app.close_view(v);
    }
}

#[test]
fn a_file_has_one_text_in_all_windows() {
    let mut t = Test::new("windows");
    let file = t.file("a.txt", "one");
    let first = t.app.open_file(t.w, &file, Default::default()).unwrap();
    let other = t.app.new_window();
    let second = t.app.open_file(other, &file, Default::default()).unwrap();
    assert_ne!(first, second);
    assert_eq!(t.app.view(first).buffer, t.app.view(second).buffer);
    // Again in each window: no more tabs.
    assert_eq!(t.app.open_file(t.w, &file, Default::default()), Some(first));
    assert_eq!(t.app.open_file(other, &file, Default::default()), Some(second));
}

#[test]
fn folders_below_others_are_watched_themselves() {
    let mut t = Test::new("below");
    let (a, b) = (t.file("p/a.txt", ""), t.file("p/sub/b.txt", ""));
    t.app.open_file(t.w, &a, Default::default());
    t.app.open_file(t.w, &b, Default::default());
    let all = t.app.watched();
    assert!(all.contains(a.parent().unwrap()));
    assert_eq!(all.contains(b.parent().unwrap()), cfg!(not(target_os = "macos")));
    // The whole folder is watched if it is open.
    t.app.open_paths(t.w, &[t.home.join("p")], true);
    assert!(!t.app.watched().contains(b.parent().unwrap()));
}

#[test]
fn a_preview_of_goto_goes_with_it() {
    let mut t = Test::new("preview");
    let (a, b) = (t.file("p/a0.txt", ""), t.file("p/a1.txt", ""));
    t.app.open_paths(t.w, &[t.home.join("p"), b], true);
    t.settle();
    t.keys("primary+p");
    t.type_("a0");
    assert!(t.app.view_of_file(&a).is_some());
    t.keys("backspace");
    t.type_("1");
    t.keys("escape");
    assert!(t.app.view_of_file(&a).is_none());
    assert_eq!(t.app.window(t.w).unwrap().tabs().count(), 1);
}

#[test]
fn pipes_and_missing_rights_open_no_tab() {
    let mut t = Test::new("pipe");
    let pipe = t.home.join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.is_ok_and(|s| s.success()));
    let before = t.app.window(t.w).unwrap().tabs().count();
    assert_eq!(t.app.open_file(t.w, &pipe, Default::default()), None);
    assert_eq!(t.app.window(t.w).unwrap().tabs().count(), before);
    assert!(matches!(t.app.effects.last(), Some(Effect::Ask(text, ..)) if text.contains("pipe")));
}

#[test]
fn a_new_file_that_another_program_makes_is_shown() {
    let mut t = Test::new("made");
    let file = t.home.join("new.txt");
    let v = t.app.open_file(t.w, &file, Default::default()).unwrap();
    std::fs::write(&file, "text").unwrap();
    t.app.files_changed(&[file]);
    t.settle();
    assert_eq!(t.app.text(v), "text");
}

#[test]
#[cfg(target_os = "linux")]
fn sessions_keep_names_that_are_no_text() {
    use std::os::unix::ffi::OsStrExt;
    let mut t = Test::new("names");
    let file = t.home.join(std::ffi::OsStr::from_bytes(b"caf\xE9.txt"));
    std::fs::write(&file, "text").unwrap();
    t.app.open_file(t.w, &file, Default::default());
    let text = json::to_string(&t.app.session());
    t.app.restore(&json::parse(&text).unwrap());
    let last = t.app.windows.last().unwrap().active_view().unwrap();
    assert_eq!(t.app.buffer(last).file.as_ref(), Some(&file));
    assert_eq!(t.app.text(last), "text");
}

#[test]
fn a_file_that_cannot_be_written_elsewhere_stays_what_it_is() {
    let mut t = Test::new("save-as-fails");
    let file = t.file("a.txt", "text");
    let v = t.app.open_file(t.w, &file, Default::default()).unwrap();
    t.settle();
    t.app.save_to(v, &file.join("no-folder.txt"));
    t.settle();
    assert_eq!(t.app.buffer(v).file.as_ref(), Some(&file));
    t.app.save_to(v, &file.with_file_name("b.txt"));
    t.settle();
    assert!(t.app.buffer(v).file.as_ref().unwrap().ends_with("b.txt"));
}

#[test]
#[cfg(target_os = "linux")]
fn huge_files_are_not_read_whole() {
    let mut t = Test::new("huge-read");
    let path = t.file("big.log", &"0123456789 abcdefghij klmnopqrst\n".repeat(1000));
    // The rest takes no place on the disk.
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(300 << 20).unwrap();
    // What this thread read so far.
    let read = || -> usize {
        let io = std::fs::read_to_string("/proc/thread-self/io").unwrap();
        io.lines().next().unwrap().strip_prefix("rchar: ").unwrap().parse().unwrap()
    };
    let before = read();
    t.app.open_file(t.w, &path, OpenFlags::default()).unwrap();
    let whole = std::fs::metadata(&path).unwrap().len() as usize;
    let read = read() - before;
    assert!(read < whole / 4, "{read} of {whole}");
}

#[test]
fn another_view_has_all_lines() {
    let mut t = Test::new("views");
    let file = t.file("a.rs", "one\ntwo\nthree\nfour\n");
    let v = t.app.open_file(t.w, &file, Default::default()).unwrap();
    t.settle();
    let rows = t.app.view(v).row_count();
    assert_eq!(rows, 5);
    t.run("clone_file", "null");
    let new = t.app.focused_view().unwrap();
    assert!(new != v);
    assert_eq!(t.app.view(new).row_count(), rows);
}

#[test]
fn saves_with_another_encoding() {
    let mut t = Test::new("save-encoding");
    let file = t.file("a.txt", "h\u{e9}");
    t.app.open_file(t.w, &file, Default::default()).unwrap();
    t.settle();
    t.run("save", r#"{"encoding": "utf-16 le with bom"}"#);
    t.settle();
    assert_eq!(std::fs::read(&file).unwrap(), [0xFF, 0xFE, b'h', 0, 0xE9, 0]);
}

#[test]
fn tabs_in_the_order_of_their_use() {
    let mut t = Test::new("stack");
    let [a, b, c] = ["a", "b", "c"].map(|n| {
        let file = t.file(&format!("{n}.txt"), n);
        t.app.open_file(t.w, &file, Default::default()).unwrap()
    });
    let mut next = |times: usize| {
        (0..times).for_each(|_| t.run("next_view_in_stack", "null"));
        t.app.control_released(t.w);
        t.app.focused_view().unwrap()
    };
    // Again and again it leads back and forth.
    assert_eq!([next(1), next(1), next(1), next(2), next(1)], [b, c, b, a, b]);
}

#[test]
fn a_mistake_in_the_settings_keeps_the_last_ones() {
    let mut t = Test::new("mistake");
    let name = "Packages/User/Preferences.sublime-settings";
    let size = |t: &Test| t.app.prefs.global().int("tab_size", 4);
    t.file(name, r#"{"tab_size": 3}"#);
    t.app.reload_packages();
    assert_eq!(size(&t), 3);
    t.file(name, r#"{"tab_size": 5, , }"#);
    t.app.reload_settings();
    assert_eq!(size(&t), 3);
    let shown = t.app.window(t.w).unwrap().message.clone().unwrap().0;
    assert!(shown.starts_with(name) && shown.contains("line 1"), "{shown}");
    t.file(name, r#"{"tab_size": 5}"#);
    t.app.reload_settings();
    assert_eq!(size(&t), 5);
}
