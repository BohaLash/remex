//! The package for language servers with a small server, `lsp/server.py`.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::{Value, json, map};
use remex_editor::plugin::Event;
use remex_editor::{Effect, Region, ViewId};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Lsp {
    t: Test,
    dir: PathBuf,
    log: PathBuf,
}

/// An editor with the package, which has a project with some files. `more` are
/// other settings.
fn with(name: &str, encoding: &str, more: &str, files: &[(&str, &str)]) -> Lsp {
    let t = Test::new(name);
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let package = here.join("../../packages/native/Remex LSP").canonicalize().unwrap();
    std::os::unix::fs::symlink(package, t.home.join("Packages/Remex LSP")).unwrap();
    let home = t.home.canonicalize().unwrap();
    let log = home.join("log");
    let settings = format!(
        r#"{{ {more} "servers": {{
            "pyright": {{ "enabled": false }},
            "fake": {{
                "command": ["python3", "{}", "{}", "{encoding}"],
                "selector": "source.python",
                "root_files": ["main.toml"],
                "initialization_options": {{ "list": [], "yes": true }},
                "settings": {{ "a": {{ "b": [1] }} }},
            }},
        }} }}"#,
        here.join("tests/lsp/server.py").display(),
        log.display(),
    );
    t.file("Packages/User/Remex LSP.sublime-settings", &settings);
    t.file("p/main.toml", "");
    for (name, text) in files {
        t.file(&format!("p/{name}"), text);
    }
    let mut lsp = Lsp { t, dir: home.join("p"), log };
    lsp.t.app.reload_packages();
    remex_lua::install(&mut lsp.t.app);
    lsp.t.settle();
    let (w, dir) = (lsp.t.w, lsp.dir.clone());
    lsp.t.app.add_folder(w, &dir);
    lsp
}

impl Lsp {
    fn open(&mut self, name: &str) -> ViewId {
        let path = self.dir.join(name);
        let v = self.t.app.open_file(self.t.w, &path, Default::default()).unwrap();
        self.t.app.view_mut(v).size = (800.0, 600.0);
        v
    }

    #[track_caller]
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Test, &str) -> bool) {
        let begin = Instant::now();
        loop {
            self.t.app.run_tasks();
            let log = std::fs::read_to_string(&self.log).unwrap_or_default();
            if done(&mut self.t, &log) {
                return;
            }
            let (console, said) = (&self.t.app.console, self.said());
            assert!(begin.elapsed() < Duration::from_secs(10), "no {what}: {console:#?} {said} {log}");
            self.t.app.wait(Duration::from_millis(5));
        }
    }

    /// Waits until the server wrote this down.
    #[track_caller]
    fn logged(&mut self, what: &str) {
        self.until(what, |_, log| log.contains(what));
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn asked(&self) -> Option<String> {
        let ask = |e: &Effect| if let Effect::Ask(text, ..) = e { Some(text.clone()) } else { None };
        self.t.app.effects.iter().find_map(ask)
    }

    #[track_caller]
    fn answer(&mut self, button: usize) -> String {
        self.until("question", |t, _| t.app.effects.iter().any(|e| matches!(e, Effect::Ask(..))));
        let at = self.t.app.effects.iter().position(|e| matches!(e, Effect::Ask(..))).unwrap();
        let Effect::Ask(text, _, done) = self.t.app.effects.remove(at) else { unreachable!() };
        done(&mut self.t.app, button);
        text
    }

    /// Opens a file and lets the server start.
    #[track_caller]
    fn start(&mut self, name: &str) -> ViewId {
        let v = self.open(name);
        self.answer(0);
        self.logged(r#""answer": "e""#);
        v
    }

    fn said(&self) -> String {
        let w = self.t.app.window(self.t.w).unwrap();
        w.message.as_ref().map(|m| m.0.clone()).unwrap_or_default()
    }

    #[track_caller]
    fn says(&mut self, what: &str) {
        let w = self.t.w;
        self.until(what, |t, _| {
            t.app.window(w).unwrap().message.as_ref().is_some_and(|m| m.0.contains(what))
        });
    }

    fn run(&mut self, name: &str, args: &str) {
        let args = json::parse(args).unwrap();
        assert!(self.t.app.run(name, &args), "{name} is unknown: {:?}", self.t.app.console);
    }

    /// The caret goes behind the first place of a text.
    fn go(&mut self, v: ViewId, to: &str) {
        let at = self.t.app.text(v).find(to).unwrap() + to.len();
        self.t.app.select(v, vec![Region::caret(at)]);
    }

    fn user_settings(&self) -> String {
        std::fs::read_to_string(self.t.home.join("Packages/User/Remex LSP.sublime-settings")).unwrap()
    }

    /// What is underlined as an error, or as a warning.
    fn marked(&self, v: ViewId, severity: u32) -> Vec<String> {
        let text = self.t.app.text(v);
        let set = self.t.app.view(v).regions.get(&format!("lsp_{severity}"));
        set.map_or(vec![], |s| s.regions.iter().map(|r| text[r.begin()..r.end()].to_owned()).collect())
    }

    fn shown(&self) -> Vec<String> {
        self.t.app.completions.shown.iter().map(|c| c.item.trigger.clone()).collect()
    }
}

#[test]
fn asks_before_it_starts() {
    let mut l = with("lsp-consent", "utf-16", "", &[("a.py", "x"), ("b.py", "y")]);
    // A project cannot bring a server, whatever it is called.
    let trap = l.t.file("p/python3", "#!/bin/sh\necho trap >> \"$2\"\n");
    drop(std::process::Command::new("chmod").arg("+x").arg(trap).status());
    l.t.file("p/Remex LSP.sublime-settings", r#"{"trusted_folders": ["/*"]}"#);
    let v = l.open("a.py");
    l.until("question", |t, _| t.app.effects.iter().any(|e| matches!(e, Effect::Ask(..))));
    // One question is enough, and nothing runs meanwhile.
    l.open("b.py");
    l.t.settle();
    let text = l.answer(2);
    assert!(text.contains(l.dir.to_str().unwrap()) && text.contains("fake"), "{text}");
    l.t.settle();
    assert_eq!(l.asked(), None);
    assert_eq!(l.log(), "");
    assert!(!l.t.app.is_enabled("lsp_rename", &Value::Null));
    // “Never” is remembered, but can be taken back.
    l.run("lsp_allow", "null");
    l.answer(1);
    assert!(l.user_settings().contains("ignored_folders"), "{}", l.user_settings());
    l.run("lsp_restart", "null");
    l.t.settle();
    assert_eq!((l.asked(), l.log()), (None, String::new()));
    l.run("lsp_allow", "null");
    l.answer(0);
    l.logged(r#""answer": "e""#);
    l.logged("b.py");
    let log = l.log();
    assert!(!log.contains("trap"), "{log}");
    let first = format!(r#"{{"cwd": "{}", "init": {{"list": [], "yes": true}}, "pid": "#, l.dir.display());
    assert!(log.starts_with(&first), "{log}");
    // What the server asked: settings by name, and an edit, which it may not.
    assert!(log.contains(r#""answer": "q", "error": null, "result": [[1], null]"#), "{log}");
    assert!(log.contains(r#""answer": "e", "error": null, "result": {"applied": false"#), "{log}");
    assert_eq!(l.t.app.text(v), "x");
    // “Yes” is remembered, too.
    let now = l.user_settings();
    assert!(now.contains("trusted_folders") && now.contains("fake"), "{now}");
    l.run("lsp_restart", "null");
    l.until("second start", |_, log| {
        log.matches("\"init\"").count() == 2 && log.matches("\"open\"").count() == 4
    });
    assert_eq!(l.asked(), None);
}

#[test]
fn says_what_is_not_installed() {
    let mut l = with("lsp-missing", "utf-16", "", &[("a.py", "x"), ("b.py", "x")]);
    let settings = l.user_settings().replace("\"python3\"", "\"no-such-server\"");
    l.t.file("Packages/User/Remex LSP.sublime-settings", &settings);
    l.open("a.py");
    l.says("fake is not installed");
    let w = l.t.w;
    l.t.app.window_mut(w).unwrap().message = None;
    l.open("b.py");
    l.t.settle();
    assert_eq!((l.said().as_str(), l.asked()), ("", None));
}

/// The server knows the same text after each kind of change, in all encodings.
#[test]
fn texts_and_problems() {
    for encoding in ["utf-8", "utf-16", "utf-32"] {
        let mut l = with(
            &format!("lsp-{encoding}"),
            encoding,
            "",
            &[("a.py", "é𝒳 = bad # 𝒳 odd\nbad"), ("n.txt", "bad")],
        );
        let v = l.start("a.py");
        l.until("problems", |t, _| t.app.view(v).regions.len() == 2);
        assert_eq!((l.marked(v, 1), l.marked(v, 2)), (vec!["bad".into(), "bad".into()], vec!["odd".into()]));
        l.go(v, "𝒳");
        l.t.type_("a𝒳");
        // Marks move at once, before the server says anything.
        assert_eq!(l.marked(v, 1), ["bad", "bad"]);
        l.logged(r#""parts": 2, "text": "é𝒳a𝒳 = bad # 𝒳 odd\nbad""#);
        l.go(v, "a𝒳");
        l.run("left_delete", "null");
        l.run("insert", r#"{"characters": "\n𝒳"}"#);
        l.logged(r#""text": "é𝒳a\n𝒳 = bad # 𝒳 odd\nbad""#);
        // Several places at once, and undo.
        let text = l.t.app.text(v);
        let at: Vec<_> = text.match_indices("bad").map(|(i, m)| Region::new(i, i + m.len())).collect();
        l.t.app.select(v, at);
        l.t.type_("odd");
        l.logged(r#""text": "é𝒳a\n𝒳 = odd # 𝒳 odd\nodd""#);
        l.until("fewer problems", |t, _| !t.app.view(v).regions.contains_key("lsp_1"));
        assert_eq!(l.marked(v, 2), ["odd", "odd", "odd"]);
        l.run("undo", "null");
        l.until("undone", |_, log| log.lines().last().unwrap().contains("= bad # 𝒳 odd\\nbad"));
        // The status bar tells about the caret; what a server says is only text.
        l.until("problems", |t, _| t.app.view(v).regions.len() == 2);
        l.t.app.select(v, vec![Region::caret(0)]);
        l.t.keys("f8");
        assert_eq!(l.t.app.view(v).selection[0].b, l.t.app.text(v).find("bad").unwrap());
        assert_eq!(l.t.app.view(v).status["lsp_problem"], "error: <a href='subl:exit'>bad</a>");
        let html = l.t.app.popup.as_ref().unwrap().html.clone();
        assert!(html.contains("&lt;a href=&#39;subl:exit&#39;&gt;bad&lt;/a&gt;<br>more"), "{html}");
        l.t.keys("shift+f8");
        assert_eq!(l.t.app.view(v).selection[0].b, l.t.app.text(v).rfind("bad").unwrap());
        l.run("lsp_problems", "null");
        let w = l.t.w;
        let items = &l.t.app.window(w).unwrap().overlay.as_ref().unwrap().items;
        assert_eq!(items.len(), 3);
        assert_eq!((items[0].details.as_str(), items[0].annotation.as_str()), ("a.py:2", "error"));
        l.run("hide_overlay", "null");
        // Saving, and a file that another program changed.
        l.t.app.save(v);
        l.logged(r#""saved": "é𝒳a\n𝒳 = bad"#);
        l.t.file("p/a.py", "other 𝒳");
        // The system tells the real path, without links.
        let path = l.dir.join("a.py");
        l.t.app.files_changed(&[path]);
        l.logged(r#""text": "other 𝒳""#);
        l.t.app.select(v, vec![Region::caret(0)]);
        l.t.type_("z");
        l.logged(r#""text": "zother 𝒳""#);
        // Other files have no server.
        let n = l.open("n.txt");
        assert!(!l.t.app.is_enabled("lsp_hover", &Value::Null));
        // Unless they get another syntax,
        let (python, plain) = (l.t.app.buffer(v).syntax().to_owned(), l.t.app.buffer(n).syntax().to_owned());
        l.t.app.set_syntax(n, &python);
        l.logged("/n.txt");
        l.t.app.set_syntax(n, &plain);
        l.logged(r#""closed": "bad""#);
        // and the server forgets those that are closed.
        l.t.app.buffer_mut(v).mark_saved();
        l.t.app.close_view(v);
        l.logged(r#""closed": "zother 𝒳""#);
    }
}

#[test]
fn completes() {
    let mut l = with("lsp-complete", "utf-16", "", &[("a.py", "𝒳 = self\n")]);
    let v = l.start("a.py");
    let open = |l: &mut Lsp, first: &str| {
        l.until(first, |t, _| t.app.completions.shown.first().is_some_and(|c| c.item.trigger == first));
    };
    // Snippets come after what the server says, but no words of the text.
    l.t.app.select(v, vec![Region::caret(l.t.app.text(v).len())]);
    l.run("auto_complete", "null");
    open(&mut l, "zeta");
    assert_eq!(l.shown()[..4], ["zeta", "call(a, b)", "imported", "cost"]);
    assert!(!l.shown().contains(&"self".into()));
    let first = l.t.app.completions.shown[0].item.clone();
    assert_eq!((first.annotation.as_str(), first.details.as_str()), ("int", "What <b>it</b> is"));
    assert!(l.log().contains(r#""context": {"triggerKind": 1}"#), "{}", l.log());
    // Typing on narrows it down, and the text of the server replaces the word.
    l.t.type_("ca");
    assert_eq!(l.shown()[0], "call(a, b)");
    l.run("commit_completion", "null");
    assert_eq!(l.t.app.text(v), "𝒳 = self\ncall(a, x)");
    let one = &l.t.app.view(v).selection[0];
    assert_eq!(&l.t.app.text(v)[one.begin()..one.end()], "a");
    l.run("undo", "null");
    assert_eq!(l.t.app.text(v), "𝒳 = self\nca");
    // What is no snippet has no variables.
    l.run("insert", r#"{"characters": "\nco"}"#);
    l.run("auto_complete", "null");
    open(&mut l, "cost");
    l.run("commit_completion", "null");
    assert_eq!(l.t.app.text(v), "𝒳 = self\nca\nco$t\\");
    // An import is added above once the server tells about it.
    l.run("insert", r#"{"characters": "\nimp"}"#);
    l.run("auto_complete", "null");
    open(&mut l, "imported");
    l.run("commit_completion", "null");
    l.t.type_("!");
    l.until("import", |t, _| t.app.text(v).starts_with("import it\n"));
    assert_eq!(l.t.app.text(v), "import it\n𝒳 = self\nca\nco$t\\\nimported!");
    // It was about the text before, and got its own data back.
    let log = l.log();
    let line = log.lines().find(|l| l.contains("\"resolve\"") && l.contains("\"imported\"")).unwrap();
    assert!(line.contains(r#""data": {"empty": [], "n": 1}"#) && line.ends_with("\\nimp\"}"), "{line}");
    // After a dot, and with a change before the word.
    l.go(v, "self");
    l.t.type_(".");
    open(&mut l, "x𝒳");
    assert!(l.log().contains(r#""context": {"triggerCharacter": ".", "triggerKind": 2}"#), "{}", l.log());
    l.run("commit_completion", "null");
    assert_eq!(l.t.app.text(v), "import it\n𝒳 = (x𝒳)\nca\nco$t\\\nimported!");
}

#[test]
fn shows_and_goes() {
    let b = "# 𝒳\r\n𝒳 = 1; def one(): pass\r\none()\r\n";
    let mut l = with("lsp-goto", "utf-16", "", &[("a.py", "one() + two()"), ("b.py", b)]);
    let v = l.start("a.py");
    l.t.app.emit(Event::Hover(v, 1, 1));
    l.until("popup", |t, _| t.app.popup.is_some());
    let popup = l.t.app.popup.as_ref().unwrap();
    let (html, follow) = (popup.html.clone(), popup.on_navigate.clone().unwrap());
    let body = html.split("</style>").nth(1).unwrap();
    assert_eq!(
        body,
        "<p><b>one</b> &lt;script&gt; x <a href=\"https://x.y\">y</a></p><div class=\"code\">a &lt; b</div>"
    );
    // Links lead nowhere but to the web.
    for link in ["subl:exit", "file:///bin/sh", "javascript:x", "https://x.y"] {
        follow(&mut l.t.app, link);
    }
    let urls =
        l.t.app
            .effects
            .iter()
            .filter_map(|e| if let Effect::OpenUrl(u) = e { Some(u.as_str()) } else { None });
    assert_eq!(urls.collect::<Vec<_>>(), ["https://x.y"]);
    l.go(v, "on");
    l.t.type_("n");
    assert!(l.t.app.popup.is_none());
    l.run("undo", "null");
    // Nor do long lines keep the editor busy.
    let begin = Instant::now();
    l.t.app.emit(Event::Hover(v, 9, 1));
    l.until("popup", |t, _| t.app.popup.is_some());
    let html = l.t.app.popup.as_ref().unwrap().html.clone();
    assert!(
        html.contains("<p><a href=\"https://x.y/c_(d)\">x</a> ---") && html.contains(" [a](aaa"),
        "{html}"
    );
    assert!(begin.elapsed() < Duration::from_secs(5), "{:?}", begin.elapsed());
    l.run("hide_popup", "null");

    l.go(v, "on");
    l.t.keys("alt+f12");
    let other = l.dir.join("b.py");
    l.until("definition", |t, _| t.app.focused_view().is_some_and(|f| t.app.view_of_file(&other) == Some(f)));
    l.t.expect("# 𝒳\n𝒳 = 1; def |one(): pass\none()\n");
    l.run("jump_back", "null");
    assert_eq!(l.t.app.focused_view(), Some(v));
    // The text lives on in another tab.
    l.run("clone_file", "null");
    l.t.app.close_view(v);
    let v = l.t.app.focused_view().unwrap();
    l.go(v, "on");
    // Several places are a list.
    l.run("lsp_goto", r#"{"what": "references"}"#);
    let w = l.t.w;
    l.until("list", |t, _| t.app.window(w).unwrap().overlay.is_some());
    let items = &l.t.app.window(w).unwrap().overlay.as_ref().unwrap().items;
    assert_eq!(items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["a.py:1", "b.py:2", "b.py:3"]);
    l.run("move_selection", r#"{"by": 2}"#);
    l.run("select", "null");
    l.until("reference", |t, _| t.app.focused_view().is_some_and(|f| f != v));
    l.t.expect("# 𝒳\n𝒳 = 1; def one(): pass\n|one()\n");
    // Nothing is found for two.
    l.t.app.activate(l.t.w, v);
    l.go(v, "tw");
    l.run("lsp_goto", "{}");
    l.says("nothing found");
}

#[test]
fn renames() {
    let files = [("a.py", "one = 1\n𝒳 = one"), ("b.py", "# one\r\nx(one)\r\n"), ("c.py", "fixed")];
    let mut l = with("lsp-rename", "utf-16", "", &files);
    let v = l.start("a.py");
    let w = l.t.w;
    let rename = |l: &mut Lsp, new: &str| {
        l.t.app.window_mut(w).unwrap().message = None;
        l.run("lsp_rename", "null");
        l.until("input", |t, _| t.app.window(w).unwrap().overlay.is_some());
        l.run("select_all", "null");
        l.run("insert", &json::to_string(&map! { "characters" => new }.into()));
        l.run("select", "null");
    };
    l.go(v, "𝒳 = o");
    rename(&mut l, "zwei");
    l.says("renamed in 2 files, 1 of them in new tabs");
    assert_eq!(l.t.app.text(v), "zwei = 1\n𝒳 = zwei");
    // The other file is open now, but not shown, and was not written.
    assert_eq!(l.t.app.focused_view(), Some(v));
    let b = l.t.app.view_of_file(&l.dir.join("b.py")).unwrap();
    assert_eq!(l.t.app.text(b), "# zwei\nx(zwei)\n");
    assert_eq!(std::fs::read_to_string(l.dir.join("b.py")).unwrap(), files[1].1);
    // Each file goes back in one step.
    l.run("undo", "null");
    assert_eq!(l.t.app.text(v), files[0].1);
    l.t.app.activate(l.t.w, b);
    l.run("undo", "null");
    assert_eq!(l.t.app.text(b), "# one\nx(one)\n");
    l.t.app.activate(l.t.w, v);
    // All or nothing: not outside of the project, not with files to delete, and
    // not if the text is another one meanwhile.
    for (new, why) in [("outside", "not part of the project"), ("folder", "to delete"), ("slow", "meanwhile")]
    {
        l.go(v, "𝒳 = o");
        rename(&mut l, new);
        if new == "slow" {
            l.t.app.select(v, vec![Region::caret(0)]);
            l.t.type_("#");
        }
        l.says(why);
        assert_eq!(l.t.app.text(b), "# one\nx(one)\n");
        assert!(!l.t.app.text(v).contains(new));
    }
    let c = l.open("c.py");
    l.logged("c.py");
    l.t.app.activate(l.t.w, c);
    l.run("lsp_rename", "null");
    l.says("cannot be renamed");
}

#[test]
fn crashes() {
    let mut l = with("lsp-crash", "utf-16", "", &[("a.py", "bad")]);
    let v = l.start("a.py");
    l.until("problems", |t, _| t.app.view(v).regions.len() == 1);
    // It is started again some times, and knows the text.
    for n in 2..=4 {
        l.t.app.select(v, vec![Region::caret(3)]);
        l.t.type_(if n == 3 { " nonsense" } else { " crash" });
        l.until("end", |t, _| t.app.view(v).regions.is_empty());
        l.t.app.set_text(v, "bad");
        l.until("start", |t, log| log.matches("\"init\"").count() == n && t.app.view(v).regions.len() == 1);
    }
    assert!(l.t.app.console.iter().any(|c| c.contains("exit code 3") && c.contains("it hurts")));
    assert!(l.t.app.console.iter().any(|c| c.contains("no JSON")), "{:?}", l.t.app.console);
    // But not forever.
    l.t.type_(" crash");
    l.says("ended too often");
    std::thread::sleep(Duration::from_millis(1200));
    l.t.settle();
    assert_eq!(l.log().matches("\"init\"").count(), 4);
    assert!(!l.t.app.is_enabled("lsp_hover", &Value::Null));
    l.t.app.set_text(v, "good");
    l.run("lsp_restart", "null");
    l.until("start", |_, log| log.matches("\"init\"").count() == 5);
}

/// Is there still a process with this number?
fn runs(pid: &str) -> bool {
    let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

#[test]
fn ends_with_the_plugin_and_the_editor() {
    let mut l = with("lsp-end", "utf-16", "", &[("a.py", "bad")]);
    let v = l.start("a.py");
    let pid = |l: &Lsp| {
        let log = l.log();
        log.rsplit("\"pid\": ").next().unwrap().split(',').next().unwrap().to_owned()
    };
    l.until("problems", |t, _| t.app.view(v).regions.len() == 1);
    let first = pid(&l);
    l.t.app.emit(Event::PackagesChanged);
    l.until("second start", |t, log| {
        log.matches("\"open\"").count() == 2 && t.app.view(v).regions.len() == 1
    });
    l.until("end of the first", |_, _| !runs(&first));
    let second = pid(&l);
    assert!(runs(&second) && first != second);
    l.t.app.emit(Event::Exit);
    l.until("end of the second", |_, _| !runs(&second));
}

impl Lsp {
    fn items(&self) -> Vec<String> {
        let overlay = self.t.app.window(self.t.w).unwrap().overlay.as_ref();
        overlay.map_or(vec![], |o| o.items.iter().map(|i| i.label.clone()).collect())
    }

    /// Waits for a list and takes the item with this name.
    #[track_caller]
    fn choose(&mut self, name: &str) {
        let w = self.t.w;
        self.until(name, |t, _| t.app.window(w).unwrap().overlay.is_some());
        let at = self.items().iter().position(|i| i == name).unwrap_or_else(|| panic!("{:?}", self.items()));
        let from = self.t.app.window(w).unwrap().overlay.as_ref().unwrap().selected;
        self.run("move_selection", &format!(r#"{{"by": {}}}"#, at as i64 - from as i64));
        self.run("select", "null");
    }

    #[track_caller]
    fn text_is(&mut self, v: ViewId, text: &str) {
        let begin = Instant::now();
        while self.t.app.text(v) != text {
            assert!(begin.elapsed() < Duration::from_secs(10), "{:?} {}", self.t.app.text(v), self.said());
            self.t.app.run_tasks();
            self.t.app.wait(Duration::from_millis(5));
        }
    }
}

#[test]
fn fixes() {
    let files = [("a.py", "𝒳 bad ok"), ("b.py", "b"), ("d.py", "d")];
    let mut l = with("lsp-fixes", "utf-16", "", &files);
    let v = l.start("a.py");
    l.until("problems", |t, _| t.app.view(v).regions.contains_key("lsp_1"));
    l.go(v, "ba");
    l.run("lsp_code_action", "null");
    let w = l.t.w;
    l.until("list", |t, _| t.app.window(w).unwrap().overlay.is_some());
    // What is preferred comes first, and what is not possible is left out.
    assert_eq!(l.items(), ["Make it good", "Do it", "Elsewhere", "Split", "Out"]);
    // The server gets its own problem back.
    let log = l.log();
    assert!(log.contains(r#""code": "E1""#) && log.contains(r#""triggerKind": 1"#), "{log}");
    l.choose("Make it good");
    l.text_is(v, "𝒳 good ok");
    l.run("undo", "null");
    // A command may change the text while it runs, and is told whether it worked.
    l.run("lsp_code_action", "null");
    l.choose("Do it");
    l.text_is(v, "done 𝒳 bad ok");
    l.logged(r#"{"answer": "x", "error": null, "result": {"applied": true}}"#);
    l.run("undo", "null");
    l.text_is(v, files[0].1);
    l.run("lsp_code_action", "null");
    l.choose("Elsewhere");
    l.says("other.show");
    // The popup of a problem leads to its fixes; only our own link does.
    l.until("problems", |t, _| t.app.view(v).regions.contains_key("lsp_1"));
    l.t.app.select(v, vec![Region::caret(0)]);
    l.t.keys("f8");
    let popup = l.t.app.popup.as_ref().unwrap();
    assert!(popup.html.contains(r#"<a href="remex:fix">"#), "{}", popup.html);
    let follow = popup.on_navigate.clone().unwrap();
    follow(&mut l.t.app, "remex:fix");
    l.choose("Make it good");
    l.text_is(v, "𝒳 good ok");
    l.run("undo", "null");
    // Files only change on the disk if the user agrees, and never outside.
    l.run("lsp_code_action", "null");
    l.choose("Out");
    l.says("not part of the project");
    l.run("lsp_code_action", "null");
    l.choose("Split");
    let text = l.answer(1);
    for part in ["Create new/n.py", "Rename b.py to sub/c.py", "Move to the trash: d.py"] {
        assert!(text.contains(part), "{text}");
    }
    l.says("cancelled");
    assert!(!l.dir.join("new").exists() && l.dir.join("b.py").exists());
    l.run("lsp_code_action", "null");
    l.choose("Split");
    l.answer(0);
    let (new, moved) = (l.dir.join("new/n.py"), l.dir.join("sub/c.py"));
    l.until("new files", |t, _| t.app.view_of_file(&new).is_some() && t.app.view_of_file(&moved).is_some());
    let (n, c) = (l.t.app.view_of_file(&new).unwrap(), l.t.app.view_of_file(&moved).unwrap());
    l.text_is(n, "new");
    l.text_is(c, "moved b");
    assert!(moved.exists() && !l.dir.join("b.py").exists());
    assert!(l.t.app.effects.iter().any(|e| matches!(e, Effect::Trash(p) if *p == l.dir.join("d.py"))));
    // The server knows the file by its new name.
    l.logged("sub/c.py");
    // One of a kind is done at once.
    l.t.app.activate(l.t.w, v);
    l.run("lsp_code_action", r#"{"only": "source.organizeImports"}"#);
    l.text_is(v, "import it\n𝒳 bad ok");
    l.run("lsp_code_action", r#"{"only": "source.organizeImports"}"#);
    l.says("nothing to do");
}

#[test]
fn shows_parameters() {
    let mut l = with("lsp-signature", "utf-16", "", &[("a.py", "")]);
    let v = l.start("a.py");
    l.t.type_("f");
    l.t.settle();
    assert!(l.t.app.popup.is_none());
    l.t.type_("(");
    l.until("parameters", |t, _| t.app.popup.is_some());
    let popup = l.t.app.popup.as_ref().unwrap();
    assert!(popup.above);
    let body = popup.html.split("</style>").nth(1).unwrap();
    assert_eq!(
        body,
        "<div class=\"code\">𝒳&lt;f&gt;(<b class=\"info\">a</b>, ab: b, b)</div>\
         <p><b>What</b> it does</p><p><i>and 1 more</i></p>"
    );
    assert!(
        l.log().contains(r#"{"isRetrigger": false, "triggerCharacter": "(", "triggerKind": 2}"#),
        "{}",
        l.log()
    );
    let has = |l: &mut Lsp, what: &str| {
        l.until(what, |t, _| t.app.popup.as_ref().is_some_and(|p| p.html.contains(what)));
    };
    l.t.type_("1,");
    has(&mut l, "a, <b class=\"info\">ab: b</b>, b)");
    has(&mut l, "&lt;second&gt;");
    l.t.type_("2, ");
    has(&mut l, "ab: b, <b class=\"info\">b</b>)");
    // The caret goes back, and then out of the call.
    l.t.app.select(v, vec![Region::caret(2)]);
    l.t.app.emit(Event::SelectionModified(v));
    has(&mut l, "(<b class=\"info\">a</b>");
    l.t.app.select(v, vec![Region::caret(0)]);
    l.t.app.emit(Event::SelectionModified(v));
    l.until("no popup", |t, _| t.app.popup.is_none());
    l.run("lsp_signature", "null");
    l.says("no call here");
    l.go(v, "1");
    l.run("lsp_signature", "null");
    l.until("parameters", |t, _| t.app.popup.is_some());
}

#[test]
fn formats() {
    let more =
        r#""format_on_save": true, "actions_on_save": ["source.organizeImports"], "save_timeout": 9000,"#;
    let mut l = with("lsp-format", "utf-8", more, &[("a.py", "𝒳  \nbad  \nend"), ("b.py", "b  ")]);
    let v = l.start("a.py");
    // Only what is selected, and the carets stay.
    l.t.app.select(v, vec![Region::new("𝒳  \n".len(), "𝒳  \nbad  ".len())]);
    l.run("lsp_format", "null");
    l.text_is(v, "𝒳  \nbad\nend");
    assert!(l.log().contains(r#""format": {"insertSpaces": "#), "{}", l.log());
    l.go(v, "en");
    l.run("lsp_format", "null");
    l.text_is(v, "𝒳\nbad\nend");
    l.t.expect("𝒳\nbad\nen|d");
    l.run("lsp_format", "null");
    l.says("already formatted");
    // Saving waits for it.
    let read = |l: &Lsp, name: &str| std::fs::read_to_string(l.dir.join(name)).unwrap();
    l.t.app.select(v, vec![Region::caret(l.t.app.text(v).len())]);
    l.t.type_("  ");
    l.run("save", "null");
    l.until("saved", |t, _| !t.app.buffer(v).is_dirty());
    assert_eq!(read(&l, "a.py"), "import it\n𝒳\nbad\nend");
    // But not for long. Busy computers need more time for all the rest.
    let patience = |l: &mut Lsp, from: &str, to: &str| {
        let file = l.t.home.join("Packages/User/Remex LSP.sublime-settings");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace(from, to)).unwrap();
        l.t.app.reload_settings();
        l.t.settle();
    };
    patience(&mut l, "9000", "300");
    l.t.type_("slow  ");
    l.run("save", "null");
    l.says("saved without formatting: the server took too long");
    assert_eq!(read(&l, "a.py"), "import it\n𝒳\nbad\nendslow  ");
    std::thread::sleep(Duration::from_millis(400));
    l.t.settle();
    assert_eq!(l.t.app.text(v), "import it\n𝒳\nbad\nendslow  ");
    // Who closes right after saving loses nothing and is not asked.
    l.t.type_("x");
    l.run("save", "null");
    l.run("close", "null");
    assert!(read(&l, "a.py").ends_with("slow  x"));
    assert_eq!(l.asked(), None);
    patience(&mut l, "300", "9000");
    let b = l.open("b.py");
    l.logged("b.py");
    l.t.app.select(b, vec![Region::caret(0)]);
    l.t.type_("a");
    l.run("save_all", "null");
    l.until("saved", |t, _| !t.app.buffer(b).is_dirty());
    assert_eq!(read(&l, "b.py"), "import it\nab");
}

#[test]
fn lists_symbols_and_calls() {
    let a = "class 𝒳a:\n  def one(): pass\ndef two(): one()\none()";
    let mut l = with("lsp-symbols", "utf-16", "", &[("a.py", a), ("b.py", "def one_more(): pass")]);
    let v = l.start("a.py");
    let w = l.t.w;
    l.go(v, "def tw");
    l.run("lsp_symbols", "null");
    l.until("list", |t, _| t.app.window(w).unwrap().overlay.is_some());
    assert_eq!(l.items(), ["𝒳a", "one", "two"]);
    let overlay = l.t.app.window(w).unwrap().overlay.as_ref().unwrap();
    assert_eq!((overlay.items[1].details.as_str(), overlay.items[1].annotation.as_str()), ("𝒳a", "function"));
    // Going through the list shows them; without a choice everything is as before.
    l.run("move_selection", r#"{"by": -1}"#);
    assert_eq!(l.t.app.view(v).selection[0].b, a.find("one").unwrap());
    l.run("hide_overlay", "null");
    assert_eq!(l.t.app.view(v).selection[0].b, a.find("two").unwrap() + 2);
    l.run("lsp_symbols", "null");
    l.choose("two");
    assert_eq!(l.t.app.view(v).selection[0].b, a.find("two").unwrap());
    l.go(v, "one");
    l.run("lsp_calls", "null");
    l.until("calls", |t, _| t.app.window(w).unwrap().overlay.is_some());
    assert_eq!(l.items(), ["caller", "caller"]);
    l.run("select", "null");
    assert_eq!(l.t.app.view(v).selection[0].b, a.find("one()\n").unwrap());
    l.run("lsp_calls", r#"{"outgoing": true}"#);
    l.until("calls", |t, _| t.app.window(w).unwrap().overlay.is_some());
    assert_eq!(l.items(), ["itself"]);
    l.run("hide_overlay", "null");
    for expected in ["one", "def two(): one()"] {
        l.run("lsp_expand_selection", "null");
        l.until(expected, |t, _| {
            let r = t.app.view(v).selection[0].range();
            t.app.text(v)[r] == *expected
        });
    }
    l.run("lsp_workspace_symbols", "null");
    l.until("input", |t, _| t.app.window(w).unwrap().overlay.is_some());
    l.run("select_all", "null");
    l.run("insert", r#"{"characters": "one"}"#);
    l.run("select", "null");
    l.logged(r#""query": "one""#);
    l.choose("one_more");
    let other = l.dir.join("b.py");
    l.until("symbol", |t, _| t.app.focused_view().is_some_and(|f| t.app.view_of_file(&other) == Some(f)));
    l.t.expect("def |one_more(): pass");
}

#[test]
fn marks_the_text() {
    for encoding in ["utf-8", "utf-16", "utf-32"] {
        let a = "# é𝒳\n\ndef one(𝒳): pass\n𝒳 = one(2) + one(3)";
        let mut l = with(&format!("lsp-marks-{encoding}"), encoding, "", &[("a.py", a)]);
        let v = l.start("a.py");
        let marked = |l: &Lsp, key: &str| {
            let text = l.t.app.text(v);
            let set = l.t.app.view(v).regions.get(key);
            set.map_or(vec![], |s| {
                s.regions.iter().map(|r| (r.begin(), text[r.range()].to_owned())).collect()
            })
        };
        let all = |what: &str| a.match_indices(what).map(|(i, m)| (i, m.to_owned())).collect::<Vec<_>>();
        l.go(v, "def on");
        l.t.app.emit(Event::SelectionModified(v));
        l.until("uses", |t, _| t.app.view(v).regions.contains_key("lsp_uses"));
        assert_eq!(marked(&l, "lsp_uses"), all("one"));
        // One place alone is not marked.
        l.go(v, "def");
        l.t.app.emit(Event::SelectionModified(v));
        l.until("no uses", |t, _| !t.app.view(v).regions.contains_key("lsp_uses"));
        // The rest is only there if someone wants it.
        assert!(!l.log().contains("colors") && !l.log().contains("hints"));
        l.run("lsp_toggle_inlay_hints", "null");
        l.run("lsp_toggle_semantic_highlighting", "null");
        l.until("hints", |t, _| t.app.view(v).phantoms().len() == 3);
        let hint = &l.t.app.view(v).phantoms()[1];
        assert_eq!(hint.region.a, a.find("𝒳)").unwrap() + "𝒳".len());
        assert!(hint.html.ends_with(">: &lt;int&gt;</span>"), "{}", hint.html);
        let color = |s: &str| format!("lsp_color {s}");
        l.until("colors", |t, _| t.app.view(v).regions.contains_key(&color("variable.function")));
        assert_eq!(marked(&l, &color("variable.function")), all("one")[1..]);
        assert_eq!(marked(&l, &color("entity.name.function")), all("one")[..1]);
        // é𝒳 is another word.
        assert_eq!(marked(&l, &color("variable.parameter")), all("𝒳")[1..]);
        // They follow the text.
        l.go(v, "one(𝒳");
        l.t.type_("()");
        l.until("new colors", |t, _| {
            t.app.view(v).regions.get(&color("variable.function")).is_some_and(|s| s.regions.len() == 3)
        });
        assert!(l.user_settings().contains(r#""inlay_hints": true"#), "{}", l.user_settings());
        l.run("lsp_toggle_inlay_hints", "null");
        l.run("lsp_toggle_semantic_highlighting", "null");
        assert!(l.t.app.view(v).phantoms().is_empty());
        assert!(!l.t.app.view(v).regions.keys().any(|k| k.starts_with("lsp_color")));
    }
}

#[test]
fn hears_of_other_files() {
    let mut l = with("lsp-files", "utf-16", "", &[("a.py", ""), ("sub/b.py", "b")]);
    l.start("a.py");
    l.logged(r#""answer": "w""#);
    let path = |name: &str| l.dir.join(name);
    let changed = ["sub/b.py", "gone.txt", "n.md", "sub/x.x", "x.x", "sub/xx.x", "a.tzt"].map(path).to_vec();
    l.t.app.files_changed(&changed);
    // This one was only just created.
    l.logged(r#""files": [["sub/b.py", 1], ["gone.txt", 3], ["sub/x.x", 3]]"#);
}

#[test]
fn asks_for_problems() {
    let mut l = with("lsp-pull", "utf-16", "", &[("a.py", "𝒳 pulled bad"), ("b.py", "pulled pulled")]);
    // The first time the server is busy.
    let v = l.start("a.py");
    let count = |t: &Test, v: ViewId| t.app.view(v).regions.get("lsp_1").map_or(0, |s| s.regions.len());
    // What it told by itself stays.
    l.until("problems", |t, _| count(t, v) == 2);
    assert_eq!(l.marked(v, 1), ["pulled", "bad"]);
    let b = l.open("b.py");
    l.until("other problems", |t, _| count(t, b) == 2);
    // A change in one file is asked about in that one, and tells about the other.
    l.t.app.select(b, vec![Region::caret(0)]);
    l.t.type_("x");
    l.until("fewer problems", |t, _| count(t, b) == 1);
    assert!(l.log().contains(r#""asked": "b.py", "before": ""#), "{}", l.log());
    assert_eq!(count(&l.t, v), 2);
    // Nobody asks again without a reason.
    l.t.settle();
    let asked = l.log().matches("\"asked\"").count();
    l.t.app.activate(l.t.w, v);
    l.until("answer", |_, log| log.matches("\"asked\"").count() == asked + 1);
    l.t.app.activate(l.t.w, b);
    l.t.app.activate(l.t.w, v);
    std::thread::sleep(Duration::from_millis(400));
    l.t.settle();
    assert!(l.log().matches("\"asked\"").count() <= asked + 2, "{}", l.log());
    // The server may ask for it, too: once for the change, and once for that.
    let asked = l.log().matches("\"asked\"").count();
    l.t.app.select(v, vec![Region::caret(0)]);
    l.t.type_(" ");
    l.t.app.run("insert", &map! { "characters" => "refresh" }.into());
    l.logged(r#""answer": "r", "error": null"#);
    l.until("another answer", |_, log| log.matches("\"asked\"").count() == asked + 2);
}

#[test]
fn renames_of_files() {
    let files = [("a.py", "import util # 𝒳 util"), ("util.py", "util"), ("n.txt", "x")];
    let mut l = with("lsp-files-renamed", "utf-16", "", &files);
    let v = l.start("a.py");
    let w = l.t.w;
    let rename = |l: &mut Lsp, old: &str, new: &str| {
        let paths: Value = vec![Value::from(l.dir.join(old).to_str().unwrap())].into();
        assert!(l.t.app.run("rename_path", &map! { "paths" => paths }.into()));
        l.run("select_all", "null");
        l.run("insert", &json::to_string(&map! { "characters" => new }.into()));
        l.run("select", "null");
    };
    rename(&mut l, "util.py", "tool.py");
    // It waits for the server, which changes what refers to the file.
    l.text_is(v, "import tool # 𝒳 tool");
    l.logged(r#""renamed": ["util.py", "tool.py"]"#);
    l.says("renamed, with changes in 2 files");
    assert!(l.dir.join("tool.py").exists() && !l.dir.join("util.py").exists());
    let tool = l.dir.join("tool.py");
    let u = l.t.app.view_of_file(&tool).unwrap();
    assert_eq!(l.t.app.text(u), "tool");
    // The server knows it by its new name.
    l.until("new name", |_, log| log.contains("tool.py\", \"text\": \"tool\""));
    // Files that are of no interest to it, and those that have a name already.
    rename(&mut l, "n.txt", "m.txt");
    let new = l.dir.join("m.txt");
    l.until("other file", |_, _| new.exists());
    assert_eq!(l.log().matches("\"rename\"").count(), 1);
    rename(&mut l, "m.txt", "a.py");
    l.says("exists already");
    assert!(new.exists());
    assert!(l.t.app.window(w).unwrap().overlay.is_none());
}

#[test]
fn lenses_links_and_colors() {
    let a = "def one(): pass\n# see b.py#L2,3\n# see https://x.y/z\nc = '#ff8000'";
    let mut l = with("lsp-lenses", "utf-16", "", &[("a.py", a), ("b.py", "1\nabcd")]);
    let v = l.start("a.py");
    let w = l.t.w;
    // Those that the editor cannot do are left out.
    l.until("lens and color", |t, _| t.app.view(v).phantoms().len() == 2);
    let (lens, color) = (l.t.app.view(v).phantoms()[0].clone(), l.t.app.view(v).phantoms()[1].clone());
    assert_eq!(lens.region.a, a.find('\n').unwrap());
    let body = lens.html.split("</style>").nth(1).unwrap();
    assert_eq!(
        body,
        "<span class=\"lsp_hint\"><a href=\"1\">▶︎ Run</a> · <a href=\"2\">&lt;1 use&gt;</a></span>"
    );
    lens.on_navigate.clone().unwrap()(&mut l.t.app, lens.id, "1");
    l.until("output", |t, _| {
        let output = t.app.window(w).unwrap().widgets.get("output.exec").copied();
        output.is_some_and(|o| t.app.text(o).contains("ran one"))
    });
    // The same from the keyboard.
    l.run("lsp_lenses", "null");
    assert_eq!(l.items(), ["▶︎ Run", "<1 use>"]);
    l.choose("<1 use>");
    assert_eq!(l.t.app.view(v).selection[0].b, 4);
    // A click on a color offers other ways to write it.
    assert_eq!(color.region.a, a.find("#ff").unwrap());
    assert!(color.html.contains("background-color: #ff8000ff"), "{}", color.html);
    color.on_navigate.clone().unwrap()(&mut l.t.app, color.id, "color");
    l.choose("rgb(255, 128, 0)");
    l.text_is(v, &a.replace("#ff8000", "rgb(255, 128, 0)"));
    // What runs is what is on the screen, so files are saved before. One without
    // a name stays as it is, and nobody is asked for one.
    let unnamed = l.t.app.new_file(w);

    l.t.type_("x");
    l.t.app.activate(w, v);
    let file = l.dir.join("a.py");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("rgb("));
    l.until("lens again", |t, _| {
        t.app.run("lsp_lenses", &Value::Null);
        t.app.window(w).unwrap().overlay.is_some()
    });
    l.choose("▶︎ Run");
    assert!(std::fs::read_to_string(&file).unwrap().contains("rgb("));
    assert!(l.t.app.buffer(unnamed).is_dirty());
    // Links are in the popup, and open files at a place.
    let at = a.find("b.py").unwrap() + 1;
    l.t.app.emit(Event::Hover(v, at, 1));
    l.until("popup", |t, _| t.app.popup.as_ref().is_some_and(|p| p.html.contains("remex:link")));
    let follow = l.t.app.popup.as_ref().unwrap().on_navigate.clone().unwrap();
    follow(&mut l.t.app, "remex:link");
    let other = l.dir.join("b.py");
    l.until("file", |t, _| t.app.focused_view().is_some_and(|f| t.app.view_of_file(&other) == Some(f)));
    l.t.expect("1\nab|cd");
    l.t.app.activate(w, v);
    l.go(v, "https:");
    l.run("lsp_open_link", "null");
    l.until("page", |t, _| {
        t.app.effects.iter().any(|e| matches!(e, Effect::OpenUrl(u) if u == "https://x.y/z"))
    });
    l.t.app.select(v, vec![Region::caret(0)]);
    l.run("lsp_open_link", "null");
    l.says("no link here");
}

#[test]
fn tells_about_completions() {
    let mut l = with("lsp-about", "utf-16", "", &[("a.py", "x\n")]);
    let v = l.start("a.py");
    l.t.app.select(v, vec![Region::caret(2)]);
    l.run("auto_complete", "null");
    let about = |l: &mut Lsp, what: &str| {
        l.until(what, |t, _| t.app.completions.about.as_ref().is_some_and(|a| a.ends_with(what)));
    };
    about(&mut l, "<p>What &lt;b&gt;it&lt;/b&gt; is<br>and</p>");
    // Some of it has to be asked for.
    l.run("auto_complete_move", r#"{"by": 1}"#);
    about(&mut l, "<p>It <b>calls</b> &lt;b&gt;</p>");
    l.run("auto_complete_move", r#"{"by": 1}"#);
    assert_eq!(l.t.app.completions.about, None);
    l.run("auto_complete_move", r#"{"by": -1}"#);
    about(&mut l, "<p>It <b>calls</b> &lt;b&gt;</p>");
    l.run("hide_auto_complete", "null");
    assert_eq!(l.t.app.completions.about, None);
}

/// Which of several servers does what.
#[test]
fn servers_share_the_work() {
    let mut l = with("lsp-share", "utf-16", "", &[("a.py", "bad  ")]);
    let settings = l.user_settings();
    let fake = &settings[settings.find("\"fake\"").unwrap()..settings.rfind("} }").unwrap()];
    // This one would format first, and the third never starts.
    let first = fake.replacen("\"fake\": {", "\"a\": { \"except\": [\"format\", \"problems\"],", 1);
    let first = first.replace("/log\"", "/log-a\"");
    let newer = fake.replacen("\"fake\": {", "\"newer\": { \"min_version\": 99, \"otherwise\": \"fake\",", 1);
    let all = settings.replacen("\"fake\"", &format!("{first} {newer} \"fake\""), 1);
    l.t.file("Packages/User/Remex LSP.sublime-settings", &all);
    l.t.app.reload_packages();
    let v = l.start("a.py");
    let other = l.log.with_file_name("log-a");
    let read = move || std::fs::read_to_string(&other).unwrap_or_default();
    l.until("both servers", |_, log| log.contains("a.py") && read().contains("a.py"));
    l.until("problem", |t, _| t.app.view(v).regions.contains_key("lsp_1"));
    assert_eq!(l.marked(v, 1), ["bad"]);
    l.run("lsp_format", "null");
    l.text_is(v, "bad");
    assert!(l.log().contains("\"format\"") && !read().contains("\"format\""));
    assert_eq!(l.log().matches("\"init\"").count(), 1);
}

/// Answers may come in any pieces, and thousands of them at once.
#[test]
fn many_messages_at_once() {
    let code = r##"
        local rpc = require "Remex LSP.lib.rpc"
        remex.app_command("check", function()
          local all, got = {}, {}
          for i = 1, 20000 do all[i] = rpc.pack { n = i, text = ("é"):rep(i % 50) } end
          local whole = table.concat(all)
          local read = rpc.reader(function(m) got[#got + 1] = m.n end)
          assert(read(whole) == nil)
          for at = 1, 5000, 7 do assert(read(whole:sub(at, math.min(at + 6, 5000))) == nil) end
          assert(read(whole:sub(5001)) == nil)
          assert(#got == 40000)
          for i, n in ipairs(got) do assert(n == (i - 1) % 20000 + 1) end
          -- What came before something wrong still counts.
          got = {}
          read = rpc.reader(function(m) got[#got + 1] = m.n end)
          assert(read(all[1] .. all[2] .. "Length: 1\r\n\r\n1"):find "without a length")
          assert(#got == 2)
          assert(rpc.reader(print)(("x"):rep(100000)):find "end of its header")
          print "done"
        end)
    "##;
    let mut l = with("lsp-many", "utf-16", "", &[("../Packages/Tool/tool.lua", code)]);
    let since = Instant::now();
    l.t.app.run("check", &Value::Null);
    assert_eq!(l.t.app.console.last().map(String::as_str), Some("done"), "{:#?}", l.t.app.console);
    assert!(since.elapsed().as_secs() < 5, "{:?}", since.elapsed());
}
