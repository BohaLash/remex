//! Tries a package for Sublime Text without a screen, and prints what works:
//! `check HOME PACKAGE`, where HOME has the folder `Packages` or `Installed
//! Packages` with the package. Everything it brings is loaded, every command
//! that it lists is run, and what goes wrong is told.
//!
//! `check HOME PACKAGE STEPS` does what a file says instead, one JSON list per
//! line: `["open", "a.html", "text with a | for the cursor"]`, `["type", …]`,
//! `["keys", "ctrl+e"]`, `["run", command, args]`, `["wait", ms]`, `["show"]`,
//! `["log"]`.
//!
//! This runs code of the package. Use a sandbox for what you do not trust.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use remex_config::{Settings, Value, json, map};
use remex_editor::prefs::{Bundle, Paths, Prefs};
use remex_editor::{App, Effect, ViewId, WindowId, quick};
use remex_syntax::{Parser, SyntaxInfo};
use remex_theme::{ColorScheme, Theme};
use std::path::Path;
use std::time::{Duration, Instant};

const SAMPLES: &[(&str, &str)] = &[
    (
        "sample.html",
        "<!DOCTYPE html>\n<html>\n<body class=\"a b\">\n  <p id=x>Text &amp; more</p>\n  <script>let a = [1, 2];</script>\n</body>\n</html>\n",
    ),
    ("sample.css", ".a, #b > p {\n  color: #ff8800;\n  margin: 0 1px;\n}\n"),
    (
        "sample.js",
        "// a comment\nfunction hello(name) {\n  var x = {\"a\": 1, 'b': [2, 3]};\n  return `Hi ${name}`;\n}\n",
    ),
    (
        "sample.py",
        "import os\n\ndef hello(name='x'):\n    \"\"\"Doc.\"\"\"\n    return [i for i in range(10)]  # note\n",
    ),
    ("sample.php", "<?php\nclass A {\n  public function b($c) { return $this->d[\"e\"]; }\n}\n"),
    (
        "sample.md",
        "# Title\n\nSome *text* with `code` and a [link](http://example.com).\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
    ),
    ("sample.json", "{\"b\": [1, 2, {\"c\": null}], \"a\": \"text\"}\n"),
    ("sample.txt", "one two three\n  four five\nhttp://example.com\n"),
];

fn settle(app: &mut App, least: Duration) {
    let begin = Instant::now();
    loop {
        let busy = app.wait(Duration::from_millis(15));
        app.run_tasks();
        if !busy && begin.elapsed() > least {
            break;
        }
        if begin.elapsed() > Duration::from_secs(8) {
            break;
        }
    }
}

/// Closes whatever a command opened, as if escape was pressed.
fn dismiss(app: &mut App) -> Vec<&'static str> {
    let mut seen = Vec::new();
    for _ in 0..5 {
        for e in std::mem::take(&mut app.effects) {
            match e {
                Effect::Ask(_, buttons, done) => {
                    seen.push("dialog");
                    done(app, buttons.len() - 1);
                }
                Effect::Dialog(_, _, done) => {
                    seen.push("file dialog");
                    done(app, vec![]);
                }
                _ => {}
            }
        }
        if let Some(w) = app.active_window.filter(|w| app.window(*w).is_some_and(|w| w.overlay.is_some())) {
            seen.push("list or input");
            quick::close(app, w, true);
        }
        if app.popup.is_some() {
            seen.push("popup");
            app.hide_popup();
        }
        settle(app, Duration::from_millis(15));
        if app.effects.is_empty() {
            break;
        }
    }
    seen
}

/// The default packages, as the program has them.
fn bundle() -> Bundle {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    let mut files = vec![];
    for part in ["vendor", "core"] {
        collect(&root.join(part), "", &mut files);
    }
    files.sort();
    let syntaxes =
        (files.iter().filter(|f| f.0.ends_with(".sublime-syntax") || f.0.ends_with(".tmLanguage")))
            .filter_map(|(n, b)| SyntaxInfo::read(&format!("Packages/{n}"), &String::from_utf8_lossy(b)))
            .collect();
    let zip = remex_config::zip::write(&files).leak();
    Bundle { packages: remex_config::zip::Zip::from_static(zip).map(std::sync::Arc::new), syntaxes }
}

fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).expect("packages can be read").flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        match e.path().is_dir() {
            true => collect(&e.path(), &path, out),
            false if name.starts_with('.') => {}
            false => out.push((path, std::fs::read(e.path()).unwrap())),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (home, package) = (Path::new(&args[0]), &args[1]);
    drop(std::fs::create_dir_all(home.join("Packages/User")));
    let prefs = Prefs::load(Paths { root: home.to_owned() }, bundle());
    let mut app = App::new(prefs, Box::new(common::Fake::default()));
    app.load_metadata();
    let w = app.new_window();
    let mut out = map! { "package" => package.as_str() };
    let packages = app.prefs.packages.clone();
    let start = format!("Packages/{package}/");
    let own = |ext: &str| -> Vec<String> {
        packages.with_extension(ext).into_iter().filter(|p| p.starts_with(&start)).collect()
    };
    let mut problems: Vec<Value> = Vec::new();
    let mut slow: Vec<String> = Vec::new();
    let mut count = |what: &str, all: usize, bad: Vec<String>| {
        if all > 0 {
            out.insert(what, format!("{}/{all}", all - bad.len()));
        }
        problems.extend(bad.into_iter().map(Value::from));
    };

    // Files with settings and the like
    for ext in [
        "sublime-settings",
        "sublime-keymap",
        "sublime-commands",
        "sublime-menu",
        "sublime-completions",
        "sublime-build",
        "sublime-mousemap",
    ] {
        let files = own(ext);
        let bad = files.iter().filter_map(|p| {
            let e = json::parse(&packages.read_text(p)?).err()?;
            Some(format!("{p}: {e}"))
        });
        count(ext, files.len(), bad.collect());
    }
    let settings = Settings::new(vec![app.prefs.settings_file("Preferences.sublime-settings")]);
    let mut vars = app.prefs.scheme(&settings).vars().clone();
    let mut files = own("sublime-color-scheme");
    files.extend(own("tmTheme"));
    let mut bad = vec![];
    for p in &files {
        match ColorScheme::load(&packages, p) {
            Some(s) => vars = s.vars().clone(),
            None => bad.push(format!("{p}: did not load")),
        }
    }
    count("color schemes", files.len(), bad);
    let files = own("sublime-theme");
    let bad = files.iter().filter_map(|p| match Theme::load(&packages, p, &settings, &vars) {
        Some(t) if t.stats().0 > 0 => {
            (t.stats().1 > 0).then(|| format!("{p}: {} unknown variables", t.stats().1))
        }
        _ => Some(format!("{p}: did not load")),
    });
    count("themes", files.len(), bad.collect());
    let set = app.prefs.syntaxes.clone();
    let syntaxes: Vec<_> = set.syntaxes().iter().filter(|s| s.path.starts_with(&start)).collect();
    let mut bad = vec![];
    for s in &syntaxes {
        let problems = set.problems(&s.path);
        if !problems.is_empty() {
            let some: Vec<_> = problems.iter().take(5).map(String::as_str).collect();
            bad.push(format!("{}: {} problems: {}", s.path, problems.len(), some.join("; ")));
        }
        let begin = Instant::now();
        for (_, text) in SAMPLES {
            Parser::new(set.clone()).parse_text(&s.path, text);
        }
        if begin.elapsed() > Duration::from_millis(500) {
            slow.push(format!("{}: slow, {:?}", s.path, begin.elapsed()));
        }
    }
    count("syntaxes", syntaxes.len(), bad);
    let snippets = own("sublime-snippet");
    let bad = snippets.iter().filter(|p| {
        packages.read_text(p).and_then(|t| remex_editor::snippet::SnippetFile::parse(&t)).is_none()
    });
    count("snippets", snippets.len(), bad.map(|p| format!("{p}: did not load")).collect());

    problems.extend(slow.into_iter().map(Value::from));

    // Plugins
    let modules = own("py").into_iter().filter(|p| !p[start.len()..].contains('/')).count();
    if modules > 0 {
        let host = remex_legacy::install(&mut app);
        let begin = Instant::now();
        while !host.is_ready() && begin.elapsed() < Duration::from_secs(20) {
            settle(&mut app, Duration::from_millis(20));
            dismiss(&mut app);
        }
        settle(&mut app, Duration::from_millis(400));
        dismiss(&mut app);
        out.insert("loading takes ms", begin.elapsed().as_millis() as i64 - 400);
        out.insert(
            "plugins",
            format!(
                "{}/{modules}",
                host.loaded()
                    .iter()
                    .filter(|m| m.split('.').next() == Some(&package.replace('.', "\u{2024}")))
                    .count()
            ),
        );
        out.insert("commands", host.commands().len());
        if let Some(steps) = args.get(2) {
            return follow(app, w, home, &std::fs::read_to_string(steps).unwrap());
        }
        out.insert("log while loading", log(&mut app));
        exercise(&mut app, w, home, &own("sublime-commands"), &host, &mut out);
    }
    out.insert("problems", problems);
    println!("{}", json::to_string(&out.into()));
    std::process::exit(0);
}

/// Does what a user would do, and prints what can be seen then.
fn follow(app: App, w: WindowId, home: &Path, steps: &str) {
    let mut t = std::mem::ManuallyDrop::new(common::Test { app, home: home.to_owned(), w });
    for line in steps.lines().filter(|l| !l.trim().is_empty()) {
        let step = json::parse(line).unwrap_or_else(|e| panic!("{line}: {e}"));
        let s = |i: usize| step.items().get(i).and_then(Value::as_str).unwrap_or("");
        match s(0) {
            "open" => {
                let path = home.join("project").join(s(1));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, s(2).replace(['|', '«', '»'], "")).unwrap();
                let v = t.app.open_file(w, &path, Default::default()).unwrap();
                t.app.view_mut(v).size = (800.0, 600.0);
                t.set(v, s(2));
                t.app.save(v);
            }
            // As fast as a person, for plugins follow what is typed.
            "type" => s(1).chars().for_each(|c| {
                t.type_(&c.to_string());
                settle(&mut t.app, Duration::from_millis(30));
            }),
            "keys" => t.keys(s(1)),
            "run" => drop(t.app.run(s(1), &step.items().get(2).cloned().unwrap_or_default())),
            "wait" => {
                let end = Instant::now() + Duration::from_millis(step.items()[1].as_i64().unwrap() as u64);
                while Instant::now() < end {
                    settle(&mut t.app, Duration::from_millis(50));
                    agree(&mut t.app);
                }
            }
            "show" => show(&mut t),
            "log" => println!("{}", json::to_string_pretty(&log(&mut t.app).into())),
            other => panic!("unknown step {other}"),
        }
        settle(&mut t.app, Duration::from_millis(150));
    }
    std::process::exit(0);
}

/// Presses the first button of messages.
fn agree(app: &mut App) {
    for e in std::mem::take(&mut app.effects) {
        match e {
            Effect::Ask(_, _, done) => done(app, 0),
            e => app.effects.push(e),
        }
    }
}

fn show(t: &mut common::Test) {
    let Some(v) = t.app.focused_view() else { return };
    println!("--- {}", t.shown());
    for (key, r) in &t.app.view(v).regions {
        println!("regions {key}: {:?} {}", r.regions.iter().map(|r| (r.a, r.b)).collect::<Vec<_>>(), r.scope);
    }
    if !t.app.view(v).status.is_empty() {
        println!("status: {:?}", t.app.view(v).status);
    }
    if let Some(o) = t.app.active_window.and_then(|w| t.app.window(w)).and_then(|w| w.overlay.as_ref()) {
        let names: Vec<_> = o.items.iter().take(5).map(|i| i.label.as_str()).collect();
        println!("list of {}: {names:?}", o.items.len());
    }
    if let Some(p) = &t.app.popup {
        println!("popup: {}", p.html.chars().take(300).collect::<String>());
    }
    let shown: Vec<_> = t.app.completions.shown.iter().take(5).map(|c| c.item.trigger.as_str()).collect();
    if !shown.is_empty() {
        println!("completions: {shown:?}");
    }
    for l in std::mem::take(&mut t.app.console) {
        println!("log: {l}");
    }
}

fn log(app: &mut App) -> Value {
    Value::Array(std::mem::take(&mut app.console).into_iter().map(Value::from).collect())
}

/// Types and saves in files of several languages, and runs the commands.
fn exercise(
    app: &mut App,
    w: WindowId,
    home: &Path,
    lists: &[String],
    host: &remex_legacy::Host,
    out: &mut remex_config::Map,
) {
    let folder = home.join("project");
    std::fs::create_dir_all(&folder).unwrap();
    app.add_folder(w, &folder);
    let mut views: Vec<ViewId> = vec![];
    for (name, text) in SAMPLES {
        std::fs::write(folder.join(name), text).unwrap();
        let Some(v) = app.open_file(w, &folder.join(name), Default::default()) else { continue };
        app.type_text(w, "a");
        settle(app, Duration::from_millis(20));
        app.save(v);
        app.run("auto_complete", &Value::Null);
        settle(app, Duration::from_millis(20));
        views.push(v);
    }
    settle(app, Duration::from_millis(300));
    dismiss(app);
    out.insert("log while editing", log(app));
    let known = host.commands();
    let mut listed: Vec<(String, Value)> = vec![];
    for path in lists {
        for c in app.prefs.packages.read_json(path).unwrap_or_default().items() {
            let Some(name) = c.str("command").filter(|n| known.iter().any(|k| k == n)) else { continue };
            let run = (name.to_owned(), c.get("args").cloned().unwrap_or_default());
            if !listed.contains(&run) {
                listed.push(run);
            }
        }
    }
    // A few are enough where a package has hundreds of the same kind.
    listed.truncate(60);
    let mut ran = vec![];
    for (i, (name, args)) in listed.iter().enumerate() {
        if !host.is_running() {
            out.insert("python ended at", name.as_str());
            break;
        }
        let v = views[i % views.len()];
        if app.views.contains_key(&v) {
            app.activate(w, v);
            app.select(v, vec![remex_editor::Region::new(2, 12)]);
        }
        app.focus_tabs(w);
        let before = app.focused_view().map(|v| app.buffer(v).change_count);
        let begin = Instant::now();
        app.run(name, args);
        settle(app, Duration::from_millis(30));
        let mut seen = dismiss(app);
        let time = begin.elapsed().as_millis() as i64;
        if app.focused_view().map(|v| app.buffer(v).change_count) != before {
            seen.push("changed text");
        }
        let seen: Vec<Value> = seen.into_iter().map(Value::from).collect();
        let args = args.clone();
        ran.push(map! { "command" => name.as_str(), "args" => args, "ms" => time, "seen" => seen, "log" => log(app) }.into());
    }
    out.insert("ran", Value::Array(ran));
}
