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
    assert!(log.contains(r#""answer": "e", "error": {"code": -32601"#), "{log}");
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
    for (new, why) in
        [("outside", "not part of the project"), ("folder", "does not work yet"), ("slow", "meanwhile")]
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
