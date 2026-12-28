//! Installs packages into an editor without a screen, from servers that are
//! only made up.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::{Value, json, map, sha256, zip};
use remex_editor::quick::OverlayMode;
use remex_editor::{App, Effect};
use remex_store::package::{self, Source};
use remex_store::{INDEX, LIST, link};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What can be downloaded, by address.
#[derive(Clone, Default)]
struct Web(Arc<Mutex<HashMap<String, Vec<u8>>>>);

impl Web {
    fn put(&self, address: &str, body: impl Into<Vec<u8>>) {
        self.0.lock().unwrap().insert(address.to_owned(), body.into());
    }

    fn list(&self, packages: &[(&str, &str, &str)]) {
        self.list_at(LIST, packages);
    }

    fn list_at(&self, list: &str, packages: &[(&str, &str, &str)]) {
        let mut all = vec![];
        for (name, version, code) in packages {
            let archive = zip::write(&files(&[("remex.json", &about(name, version)), ("main.lua", code)]));
            let file = format!("{name}-{version}.zip");
            let sum = sha256::hex(&archive[..]).unwrap();
            self.put(&format!("{list}{file}"), archive);
            let entry = map! { "name" => *name, "version" => *version, "file" => file, "sha256" => sum };
            all.push(Value::from(entry));
        }
        self.put(&format!("{list}{INDEX}"), json::to_string(&map! { "packages" => all }.into()));
    }

    /// Puts a commit at the end of a branch.
    fn push(&self, repo: &str, branch: &str, commit: &str, list: &[(&str, &str)]) {
        let line = |s: String| format!("{:04x}{s}", s.len() + 4);
        let refs = [
            line("# service=git-upload-pack\n".into()),
            "0000".into(),
            line(format!("{commit} HEAD\0agent=git\n")),
            line(format!("{commit} refs/heads/{branch}\n")),
            "0000".into(),
        ];
        self.put(&link::refs_address(repo), refs.concat());
        let list: Vec<_> = list.iter().map(|(n, b)| (format!("root-{commit}/{n}"), *b)).collect();
        let list: Vec<_> = list.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let mut archive = zip::write(&files(&list));
        archive.truncate(archive.len() - 2);
        archive.extend([40, 0]);
        archive.extend(commit.bytes());
        self.put(&link::archives(repo, commit)[0], archive);
    }
}

fn files(list: &[(&str, &str)]) -> package::Files {
    list.iter().map(|(n, b)| ((*n).to_owned(), b.as_bytes().to_vec())).collect()
}

fn about(name: &str, version: &str) -> String {
    format!(r#"{{"name": "{name}", "version": "{version}"}}"#)
}

/// A plugin with a command that tells its version.
fn says(text: &str) -> String {
    format!("remex.app_command('say', function() print('{text}') end)")
}

fn start(name: &str) -> (Test, Web) {
    let mut t = Test::new(name);
    let web = Web::default();
    let known = web.clone();
    remex_store::install_with(
        &mut t.app,
        Arc::new(move |a| {
            let found = known.0.lock().unwrap().get(a).cloned();
            found.ok_or_else(|| format!("{a}: The requested URL returned error: 404"))
        }),
    );
    remex_lua::install(&mut t.app);
    t.settle();
    (t, web)
}

fn question(app: &App) -> Option<usize> {
    app.effects.iter().position(|e| matches!(e, Effect::Ask(..)))
}

/// Waits for a dialog, chooses a button, and returns the text.
#[track_caller]
fn answer(t: &mut Test, button: usize) -> String {
    assert!(t.until(|a| question(a).is_some()), "nothing was asked");
    let i = question(&t.app).unwrap();
    let Effect::Ask(text, _, done) = t.app.effects.remove(i) else { unreachable!() };
    done(&mut t.app, button);
    text
}

/// Waits for a list, chooses an item, and returns all of them.
#[track_caller]
fn pick(t: &mut Test, label: &str) -> Vec<(String, String)> {
    let w = t.w;
    let is_open = |a: &App| a.window(w).and_then(|w| w.overlay.as_ref()).is_some();
    assert!(t.until(|a| is_open(a)), "there is no list: {:?}", t.app.effects.len());
    let overlay = t.app.window_mut(w).unwrap().overlay.take().unwrap();
    let items: Vec<_> = overlay.items.iter().map(|i| (i.label.clone(), i.annotation.clone())).collect();
    let OverlayMode::List { pick: Some(pick), .. } = overlay.mode else { panic!("not a list") };
    let i = items.iter().position(|i| i.0 == label).unwrap_or_else(|| panic!("no {label} in {items:?}"));
    pick(&mut t.app, i);
    items
}

#[track_caller]
fn wait_for(t: &mut Test, name: &str) {
    let path = format!("Packages/{name}/main.lua");
    assert!(t.until(|a| a.prefs.packages.contains(&path)), "{name} was not installed");
}

/// What the command of the installed plugin says.
fn say(t: &mut Test) -> String {
    t.app.console.clear();
    t.app.run("say", &Value::Null);
    t.app.console.join("|")
}

#[test]
fn from_the_list() {
    let (mut t, web) = start("store-list");
    web.list(&[("Remex Git", "1.0", &says("git 1")), ("Tool", "0.1", "")]);
    t.run("packages_install", "");
    let items = pick(&mut t, "Git");
    assert_eq!(items, [("Git".into(), "1.0".into()), ("Tool".into(), "0.1".into())]);
    wait_for(&mut t, "Remex Git");
    assert_eq!(say(&mut t), "git 1");
    // It is there after a restart, too.
    let again = common::app_in(&t.home);
    assert!(again.prefs.packages.contains("Packages/Remex Git/main.lua"));

    // Now there is only the other one, and nothing to update.
    t.run("packages_install", "");
    assert_eq!(pick(&mut t, "Tool").len(), 1);
    wait_for(&mut t, "Tool");
    t.run("packages_update", "");
    t.settle();
    assert!(t.app.window(t.w).unwrap().overlay.is_none());

    web.list(&[("Remex Git", "1.1", &says("git 2")), ("Tool", "0.2", "x = 1")]);
    t.run("packages_update", "");
    let items = pick(&mut t, "Update All");
    assert_eq!(items[1], ("Git".into(), "1.0 → 1.1".into()));
    assert!(t.until(|a| a.prefs.packages.read_text("Packages/Tool/main.lua").unwrap() == "x = 1"));
    assert_eq!(say(&mut t), "git 2");

    t.run("packages_remove", "");
    pick(&mut t, "Git");
    assert!(!t.app.prefs.packages.contains("Packages/Remex Git/main.lua"));
    assert_eq!(say(&mut t), "unknown command: say");
}

#[test]
fn downloads_are_checked() {
    let (mut t, web) = start("store-sums");
    t.run("packages_install", "");
    assert!(answer(&mut t, 0).contains("cannot be read"));
    web.list(&[("Tool", "1", "")]);
    web.put(&format!("{LIST}Tool-1.zip"), zip::write(&files(&[("main.lua", "bad()")])));
    t.run("packages_install", "");
    pick(&mut t, "Tool");
    assert!(answer(&mut t, 0).contains("damaged"));
    assert!(package::installed(&t.app.prefs.paths.native()).is_empty());
}

fn use_lists(t: &mut Test, lists: &str) {
    let text = format!(r#"{{"package_lists": [{lists}]}}"#);
    t.file("Packages/User/Preferences.sublime-settings", &text);
    t.app.reload_packages();
}

#[test]
fn from_other_lists() {
    let (mut t, web) = start("store-lists");
    let other = "https://example.org/tools/";
    web.list(&[("Tool", "1", &says("ours"))]);
    web.list_at(other, &[("Tool", "2", &says("theirs")), ("Extra", "1", "")]);

    // Written in different ways, and one that is not there.
    use_lists(
        &mut t,
        &format!(r#""{LIST}", "https://example.org/tools/index.json", "{other}", "https://none.org/x""#),
    );
    t.run("packages_install", "");
    let items = pick(&mut t, "Extra");
    let names: Vec<_> = items.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(names, ["Tool", "Tool", "Extra"]);
    let text = answer(&mut t, 0);
    assert!(text.contains("none.org/x cannot be read"), "{text}");
    // Only the list of Remex needs no question.
    let text = answer(&mut t, 0);
    assert!(text.contains("“Extra” 1") && text.contains("the list example.org/tools"), "{text}");
    wait_for(&mut t, "Extra");

    // Updates come from the same list only.
    use_lists(&mut t, &format!(r#""{LIST}""#));
    t.run("packages_install", "");
    pick(&mut t, "Tool");
    wait_for(&mut t, "Tool");
    assert_eq!(say(&mut t), "ours");
    use_lists(&mut t, &format!(r#""{other}", "{LIST}""#));
    t.run("packages_update", "");
    t.settle();
    assert!(t.app.window(t.w).unwrap().overlay.is_none());
    web.list_at(other, &[("Tool", "3", ""), ("Extra", "2", "y = 1")]);
    t.run("packages_update", "");
    assert_eq!(pick(&mut t, "Extra"), [("Extra".into(), "1 → 2".into())]);
    assert!(t.until(|a| a.prefs.packages.read_text("Packages/Extra/main.lua").unwrap() == "y = 1"));

    // A list that was taken out is not asked any more.
    use_lists(&mut t, "");
    web.0.lock().unwrap().clear();
    t.run("packages_update", "");
    t.settle();
    assert!(question(&t.app).is_none());
    t.run("packages_install", "");
    t.settle();
    assert!(question(&t.app).is_none());
    use_lists(&mut t, r#""http://example.org/", "https://me:secret@example.org/""#);
    t.run("packages_install", "");
    let text = answer(&mut t, 0);
    assert_eq!(text.matches("not a plain address").count(), 2, "{text}");
}

#[test]
fn from_a_repository() {
    let (mut t, web) = start("store-repo");
    let (one, two) = ("1".repeat(40), "2".repeat(40));
    let repo = "github.com/someone/tool";
    web.push(repo, "main", &one, &[("main.lua", &says("one")), ("README.md", "")]);

    // Nothing happens without a yes.
    let link = r#"{"link": "https://github.com/someone/tool"}"#;
    t.run("packages_install_from_link", link);
    let text = answer(&mut t, 1);
    assert!(text.contains("github.com/someone/tool, commit 1111111"), "{text}");
    t.settle();
    assert!(package::installed(&t.app.prefs.paths.native()).is_empty());

    t.run("packages_install_from_link", link);
    answer(&mut t, 0);
    wait_for(&mut t, "tool");
    assert_eq!(say(&mut t), "one");

    web.push(repo, "main", &two, &[("main.lua", &says("two"))]);
    t.run("packages_update", "");
    assert_eq!(pick(&mut t, "tool"), [("tool".into(), "1111111 → 2222222".into())]);
    assert!(t.until(|a| !a.prefs.packages.contains("Packages/tool/README.md")));
    assert_eq!(say(&mut t), "two");

    // A commit stays what it is, even if there is a newer one.
    t.run("packages_install_from_link", &format!(r#"{{"link": "{repo}/commit/{one}"}}"#));
    assert!(answer(&mut t, 0).contains("replaces"));
    assert!(t.until(|a| a.prefs.packages.contains("Packages/tool/README.md")));
    t.run("packages_update", "");
    t.settle();
    assert!(t.app.window(t.w).unwrap().overlay.is_none());

    // The branch of an installed package may go.
    t.run("packages_install_from_link", &format!(r#"{{"link": "{repo}/tree/main"}}"#));
    assert!(answer(&mut t, 0).contains("branch main"));
    assert!(t.until(|a| !a.prefs.packages.contains("Packages/tool/README.md")));
    web.push(repo, "other", &two, &[("main.lua", "")]);
    t.run("packages_update", "");
    assert!(answer(&mut t, 0).contains("refs/heads/main"));
}

#[test]
fn links_that_lead_nowhere() {
    let (mut t, web) = start("store-links");
    web.push("github.com/a/b", "main", &"1".repeat(40), &[("main.rs", "")]);
    for (link, problem) in [
        ("github.com/a/b/pull/1", "not a repository"),
        ("github.com/a/none", "no public repository"),
        ("github.com/a/b#dev", "no branch"),
        ("github.com/a/b", "nothing in it"),
        ("github.com/a/b/tree/main/sub", "no folder"),
    ] {
        t.run("packages_install_from_link", &format!(r#"{{"link": "{link}"}}"#));
        let text = answer(&mut t, 0);
        assert!(text.contains(problem), "{link}: {text}");
    }
    // An archive of another commit
    let archive = web.0.lock().unwrap()[&link::archives("github.com/a/b", &"1".repeat(40))[0]].clone();
    web.put(&link::archives("github.com/a/b", &"3".repeat(40))[0], archive);
    t.run("packages_install_from_link", &format!(r#"{{"link": "github.com/a/b#{}"}}"#, "3".repeat(40)));
    assert!(answer(&mut t, 0).contains("another commit"));
}

#[test]
fn from_the_disk() {
    let (mut t, _) = start("store-disk");
    t.file("mine/My Tool/main.lua", &says("folder"));
    t.file("mine/My Tool/.git/config", "");
    let path = t.home.join("mine/My Tool");
    t.run(
        "packages_install_from_disk",
        &json::to_string(&map! { "path" => path.display().to_string() }.into()),
    );
    answer(&mut t, 0);
    wait_for(&mut t, "My Tool");
    assert_eq!(say(&mut t), "folder");
    let there = package::installed(&t.app.prefs.paths.native());
    assert_eq!(there[0].source, Some(Source::Disk(path)));

    // An archive with the same name in it takes its place, whatever the case.
    let archive = t.home.join("x.zip");
    let list = files(&[("t/remex.json", &about("my tool", "2")), ("t/main.lua", &says("zip"))]);
    std::fs::write(&archive, zip::write(&list)).unwrap();
    t.run("packages_install_from_disk", "");
    let i = t.app.effects.iter().position(|e| matches!(e, Effect::Dialog(..))).unwrap();
    let Effect::Dialog(_, _, done) = t.app.effects.remove(i) else { unreachable!() };
    done(&mut t.app, vec![archive]);
    assert!(answer(&mut t, 0).contains("“my tool” 2"));
    wait_for(&mut t, "my tool");
    assert_eq!(say(&mut t), "zip");
    assert_eq!(package::installed(&t.app.prefs.paths.native()).len(), 1);
}

/// Files of two packages with the same name would be mixed.
#[test]
fn other_packages_stay_as_they_are() {
    let (mut t, web) = start("store-names");
    web.push("github.com/a/markdown", "main", &"1".repeat(40), &[("main.lua", "")]);
    t.run("packages_install_from_link", r#"{"link": "github.com/a/markdown"}"#);
    assert!(answer(&mut t, 0).contains("another package “markdown”"));
    assert!(package::installed(&t.app.prefs.paths.native()).is_empty());
}
