//! The package `Remex Rustfmt` with the real rustfmt, and how files wait for plugins
//! before they are saved.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_editor::{Effect, Region, ViewId};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SETTINGS: &str = "Packages/User/Remex Rustfmt.sublime-settings";

struct Rust {
    t: Test,
    dir: PathBuf,
}

impl Rust {
    fn new(name: &str, settings: &str, files: &[(&str, &str)]) -> Rust {
        let mut t = Test::new(name);
        let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/native/Remex Rustfmt");
        std::os::unix::fs::symlink(package.canonicalize().unwrap(), t.home.join("Packages/Remex Rustfmt"))
            .unwrap();
        fs::write(t.home.join(SETTINGS), settings).unwrap();
        let dir = t.home.join("work");
        for (path, text) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        t.app.reload_packages();
        remex_lua::install(&mut t.app);
        t.settle();
        Rust { t, dir }
    }

    fn open(&mut self, name: &str) -> ViewId {
        let v = self.t.app.open_file(self.t.w, &self.dir.join(name), Default::default()).unwrap();
        self.t.app.view_mut(v).size = (800.0, 600.0);
        v
    }

    fn message(&self) -> String {
        self.t.app.window(self.t.w).unwrap().message.clone().map_or(String::new(), |m| m.0)
    }

    #[track_caller]
    fn says(&mut self, text: &str) {
        let w = self.t.w;
        let said =
            self.t.until(|a| a.window(w).unwrap().message.as_ref().is_some_and(|m| m.0.contains(text)));
        assert!(said, "{:?} {:#?}", self.message(), self.t.app.console);
        assert!(!self.t.app.console.iter().any(|l| l.contains(".lua")), "{:#?}", self.t.app.console);
    }

    /// Formats the text, and checks that this is one step.
    #[track_caller]
    fn formats(&mut self, v: ViewId, before: &str, after: &str) {
        self.t.set(v, before);
        self.t.run("rustfmt", "");
        self.says("Rustfmt: formatted");
        self.t.expect(after);
        self.t.run("undo", "");
        assert_eq!(self.t.app.text(v), before.replace('|', ""));
        self.t.app.window_mut(self.t.w).unwrap().message = None;
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap()
    }

    fn asked(&mut self) -> bool {
        self.t.app.effects.iter().any(|e| matches!(e, Effect::Ask(..)))
    }
}

/// A program in place of rustfmt.
fn script(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("fake.sh");
    fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    path
}

#[test]
fn formats() {
    let mut r = Rust::new("rustfmt", "{}", &[("a.rs", ""), ("rustfmt.toml", "tab_spaces = 3\n")]);
    let v = r.open("a.rs");
    // Its own settings count, and the carets stay at their words.
    r.formats(
        v,
        "fn  main( ) {\nlet é=1 ;foo(|é);\n  if é==1{ba|r()}\n}",
        "fn main() {\n   let é = 1;\n   foo(|é);\n   if é == 1 {\n      ba|r()\n   }\n}\n",
    );
    r.t.set(v, "fn a() {}\n");
    r.t.run("rustfmt", "");
    r.says("already formatted");
    // An empty file stays empty.
    r.t.set(v, "\n");
    r.t.run("rustfmt", "");
    r.says("already formatted");
    assert_eq!(r.t.app.text(v), "\n");
    // Nothing changes if something is wrong, and the caret goes there.
    r.t.set(v, "|fn a() {}\nfn  b() { let é = ; }\n");
    r.t.run("rustfmt", "");
    r.says("Rustfmt: line 2: ");
    r.t.expect("fn a() {}\nfn  b() { let é = |; }\n");
    // A text without a file, with the same keys as in the menu.
    let v = r.t.open("Rust", "async  fn a(){}|");
    r.t.keys("super+k super+f");
    r.says("Rustfmt: formatted");
    assert_eq!(r.t.app.text(v), "async fn a() {}\n");
    // Other languages have no such command.
    let v = r.t.open("Python", "a  = 1");
    r.t.app.run("rustfmt", &remex_config::Value::Null);
    let begin = Instant::now();
    r.t.until(|_| begin.elapsed() > Duration::from_millis(500));
    assert_eq!(r.message(), "Rustfmt: formatted");
    assert_eq!(r.t.app.text(v), "a  = 1");
}

#[test]
fn finds_the_edition() {
    let root = "[workspace]\nmembers = [\"x\"]\n[workspace.package]\nversion = \"1\"\nedition = \"2018\"\n";
    let mut r = Rust::new(
        "rustfmt-edition",
        r#"{"edition": "2021"}"#,
        &[
            (
                "own/Cargo.toml",
                "[package]\nname = \"a\" # edition = \"1\"\nedition = \"2024\"\n[dependencies]\nedition = \"3\"\n",
            ),
            ("own/src/deep/a.rs", ""),
            ("old/Cargo.toml", "[package]\nname = \"old\"\n"),
            ("old/a.rs", ""),
            ("ws/Cargo.toml", root),
            ("ws/x/Cargo.toml", "[package]\nname = \"x\"\nedition.workspace = true\n"),
            ("ws/x/src/a.rs", ""),
            ("ws/y/Cargo.toml", "[package]\r\nedition = { workspace = true }\r\n"),
            ("ws/y/a.rs", ""),
            ("none/a.rs", ""),
            ("set/rustfmt.toml", "edition = \"2015\"\n"),
            ("set/a.rs", ""),
        ],
    );
    let program = script(&r.dir, "cat > /dev/null; echo \"$PWD: $* $RUSTUP_AUTO_INSTALL\"");
    fs::write(r.t.home.join(SETTINGS), format!(r#"{{"edition": "2021", "command": [{program:?}, "-q"]}}"#))
        .unwrap();
    r.t.app.reload_settings();
    for (file, want) in [
        ("own/src/deep/a.rs", "-q --edition 2024 0"),
        ("old/a.rs", "-q --edition 2015 0"),
        ("ws/x/src/a.rs", "-q --edition 2018 0"),
        ("ws/y/a.rs", "-q --edition 2018 0"),
        ("none/a.rs", "-q --edition 2021 0"),
        ("set/a.rs", "-q 0"),
    ] {
        let v = r.open(file);
        r.t.set(v, "x");
        r.t.run("rustfmt", "");
        assert!(r.t.until(|a| a.text(v) != "x"), "{file}: {} {:#?}", r.message(), r.t.app.console);
        let folder = r.dir.join(file).parent().unwrap().canonicalize().unwrap();
        assert_eq!(r.t.app.text(v), format!("{}: {want}\n", folder.display()), "{file}");
    }
    // A program in an opened folder is not to be trusted.
    let dir = r.dir.clone();
    r.t.app.open_paths(r.t.w, &[dir], true);
    r.t.run("rustfmt", "");
    let v = r.t.app.focused_view().unwrap();
    let text = r.t.app.text(v);
    r.t.settle();
    assert_eq!(r.t.app.text(v), text);
}

#[test]
fn formats_when_saving() {
    let files = [("a.rs", "fn  a(){}"), ("b.rs", "fn  b(){}"), ("c.txt", "c"), ("bad.rs", "fn")];
    let mut r = Rust::new("rustfmt-save", "{}", &files);
    let a = r.open("a.rs");
    r.t.app.select(a, vec![Region::caret(0)]);
    r.t.type_(" ");
    r.t.run("save", "");
    assert_eq!(r.read("a.rs"), " fn  a(){}", "only if the user wants it");
    r.t.run("rustfmt_toggle_on_save", "");
    r.says("files are formatted when you save them");
    r.t.run("save", "");
    assert!(r.t.until(|a_| a_.text(a) == "fn a() {}\n"));
    assert!(!r.t.app.buffer(a).is_dirty());
    assert_eq!(r.read("a.rs"), "fn a() {}\n");

    // All files at once, also of other kinds.
    r.t.type_(" ");
    for name in ["b.rs", "c.txt", "bad.rs"] {
        let v = r.open(name);
        r.t.app.select(v, vec![Region::caret(0)]);
        r.t.type_(" ");
    }
    let all = [a, r.open("b.rs"), r.open("c.txt"), r.open("bad.rs")];
    r.t.run("save_all", "");
    assert!(r.t.until(|x| all.iter().all(|v| !x.buffer(*v).is_dirty())), "{}", r.message());
    assert_eq!([r.read("a.rs"), r.read("b.rs")], ["fn a() {}\n", "fn b() {}\n"]);
    // What cannot be formatted is saved as it is.
    assert_eq!([r.read("c.txt"), r.read("bad.rs")], [" c", " fn"]);
    r.t.app.activate(r.t.w, all[3]);
    r.t.run("save", "");
    r.says("Rustfmt: saved without formatting: line 1: ");

    // What a plugin saves is on the disk when it goes on.
    r.t.app.activate(r.t.w, a);
    r.t.type_("  ");
    r.t.run("eval", r#"{"code": "view:run_command('save')"}"#);
    assert!(!r.t.app.buffer(a).is_dirty());
    assert!(r.read("a.rs").starts_with("  "));
    r.t.settle();
    assert!(!r.t.app.buffer(a).is_dirty());
}

#[test]
fn saves_even_if_plugins_are_slow() {
    let mut r = Rust::new("rustfmt-slow", "{}", &[("a.rs", "a"), ("b.rs", "b"), ("c.rs", "c")]);
    // It is not in an opened folder.
    let program = script(&r.dir, "sleep 5; cat");
    let settings = format!(r#"{{"format_on_save": true, "save_timeout": 150, "command": [{program:?}]}}"#);
    fs::write(r.t.home.join(SETTINGS), settings).unwrap();
    r.t.app.reload_settings();
    let a = r.open("a.rs");
    r.t.type_("1");
    r.t.run("save", "");
    // Twice is not twice as long, and what is typed meanwhile is saved, too.
    r.t.type_("2");
    r.t.run("save", "");
    assert!(r.t.app.buffer(a).is_dirty());
    assert_eq!(r.read("a.rs"), "a");
    r.says("Rustfmt: saved without formatting: ");
    assert!(r.read("a.rs").contains("12"));
    assert!(!r.t.app.buffer(a).is_dirty());
    // An answer that is late changes nothing.
    std::thread::sleep(Duration::from_millis(500));
    r.t.settle();
    assert!(!r.t.app.buffer(a).is_dirty());

    // Closing and quitting do not wait, and nobody is asked.
    let b = r.open("b.rs");
    r.t.type_("3");
    r.t.run("save", "");
    r.t.run("close", "");
    assert!(!r.t.app.views.contains_key(&b) && !r.asked());
    assert!(r.read("b.rs").contains('3'));
    r.open("c.rs");
    r.t.type_("4");
    r.t.run("save", "");
    r.t.app.quit();
    assert!(r.read("c.rs").contains('4'));
}

#[test]
fn waits_for_several_plugins() {
    // One is ready at once, one later, and one after that.
    let first = "remex.on('pre_save', function(view, wait) if wait then wait()() end end)";
    let second = "remex.on('pre_save', function(view, wait)
        if not wait then return view:insert(0, 'now ') end
        local save, waits = wait(3000)
        remex.set_timeout(function()
          assert(waits())
          view:insert(0, 'x')
          save()
          assert(not waits())
          save()
        end, 30)
      end)";
    let third = "remex.on('pre_save', function(view, wait)
        if not wait then return end
        local save = wait(3000)
        remex.set_timeout(function() view:insert(0, 'y'); save() end, 90)
      end)";
    let files = [
        ("a.txt", "a"),
        ("../Packages/P1/p.lua", first),
        ("../Packages/P2/p.lua", second),
        ("../Packages/P3/p.lua", third),
    ];
    let mut r = Rust::new("save-wait", "{}", &files);
    let a = r.open("a.txt");
    r.t.run("save", "");
    assert!(r.t.until(|x| x.text(a) == "yxa" && !x.buffer(a).is_dirty()), "{:#?}", r.t.app.console);
    assert_eq!(r.read("a.txt"), "yxa");
    // Nobody can wait here.
    r.t.app.save(a);
    assert_eq!(r.read("a.txt"), "now yxa");
    assert!(!r.t.app.console.iter().any(|l| l.contains(".lua")), "{:#?}", r.t.app.console);
}

/// Runs the editor until `done`, and returns the longest time that it was busy at once.
#[track_caller]
fn longest_pause(t: &mut Test, mut done: impl FnMut(&Test) -> bool) -> Duration {
    let (begin, mut longest) = (Instant::now(), Duration::ZERO);
    while !done(t) {
        assert!(begin.elapsed() < Duration::from_secs(60), "{:#?}", t.app.console);
        std::thread::sleep(Duration::from_millis(1));
        let now = Instant::now();
        t.app.run_tasks();
        longest = longest.max(now.elapsed());
    }
    longest
}

/// Large files that stay on the disk, with the line endings and the mark that they
/// have there. Something quick stands in for rustfmt, as that takes long for them.
#[test]
fn formats_files_that_stay_on_the_disk() {
    let messy: String = (0..80_000).map(|i| format!("  let é{i}=[{i} ,  {i}];\r\n")).collect();
    let messy = format!("\u{feff}{messy}");
    let mut r = Rust::new("rustfmt-disk", "{}", &[("a.rs", &messy), ("b.rs", &messy)]);
    let program = script(
        &r.dir,
        "sleep 0.3; tr -d '\\r' | sed -e '1s/^\u{feff}//' -e 's/^  let/    let/' -e 's/=/ = /'",
    );
    let settings = |more: &str| format!(r#"{{"command": [{program:?}]{more}}}"#);
    fs::write(r.t.home.join(SETTINGS), settings("")).unwrap();
    let prefs = r.t.home.join("Packages/User/Preferences.sublime-settings");
    fs::write(prefs, r#"{"huge_file_size": 1048576}"#).unwrap();
    r.t.app.reload_packages();
    let v = r.open("a.rs");
    assert!(r.t.app.buffer(v).huge.is_some());
    assert!(r.t.until(|a| a.rope(v).is_indexed()));
    let caret = messy.find("70000]").unwrap();
    r.t.app.select(v, vec![Region::caret(caret)]);

    r.t.run("rustfmt", "");
    assert!(r.t.until(|a| a.view(v).status.contains_key("rustfmt")));
    let wanted = messy.replace("  let", "    let").replace('=', " = ");
    let count = r.t.app.buffer(v).change_count;
    let pause = longest_pause(&mut r.t, |t| t.app.buffer(v).change_count != count);
    assert!(pause < Duration::from_millis(if cfg!(debug_assertions) { 1500 } else { 100 }), "{pause:?}");
    assert!(r.t.app.text(v) == wanted);
    let caret = wanted.find("70000]").unwrap();
    assert_eq!(r.t.app.view(v).selection.first(), Region::caret(caret));
    assert!(!r.t.app.view(v).status.contains_key("rustfmt"));
    r.t.run("save", "");
    assert!(r.t.until(|a| !a.buffer(v).is_dirty()));
    assert!(r.read("a.rs") == wanted);
    r.t.run("undo", "");
    assert!(r.t.app.text(v) == messy);

    // Someone who types meanwhile keeps the text.
    r.t.run("rustfmt", "");
    assert!(r.t.until(|a| a.view(v).status.contains_key("rustfmt")));
    r.t.type_("x");
    r.says("stopped, because the text has changed");
    assert!(!r.t.app.view(v).status.contains_key("rustfmt"));
    // What is too large does not start.
    fs::write(r.t.home.join(SETTINGS), settings(r#", "max_size": 1"#)).unwrap();
    r.t.app.reload_settings();
    r.t.run("rustfmt", "");
    r.says("the file is larger than “max_size” in the settings");

    // The same when it is saved, which happens in the background.
    let more = r#", "max_size": 1, "format_on_save": true"#;
    fs::write(r.t.home.join(SETTINGS), settings(more)).unwrap();
    r.t.app.reload_settings();
    r.t.run("save", "");
    r.says("Rustfmt: saved without formatting: the file is larger");
    assert!(r.read("a.rs").contains('x'));

    // One that is not too large is formatted first.
    fs::write(r.t.home.join(SETTINGS), settings(r#", "format_on_save": true, "save_timeout": 30000"#))
        .unwrap();
    r.t.app.reload_settings();
    let v = r.open("b.rs");
    assert!(r.t.until(|a| a.rope(v).is_indexed()));
    r.t.app.select(v, vec![Region::caret(messy.len())]);
    r.t.type_(" ");
    r.t.run("save", "");
    assert!(r.t.until(|a| !a.buffer(v).is_dirty()));
    assert!(r.read("b.rs").starts_with(&wanted));
}
