//! Runs the package Remex Git with the real Git, in repositories of its own.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::json;
use remex_editor::plugin::Event;
use remex_editor::{App, Effect, Region, ViewId};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

/// Nothing of the user or the system may change what the tests see.
fn isolate() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        for (k, v) in [
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_NAME", "Ann <b>& Co"),
            ("GIT_AUTHOR_EMAIL", "ann@localhost"),
            ("GIT_COMMITTER_NAME", "Ann"),
            ("GIT_COMMITTER_EMAIL", "ann@localhost"),
            // Left over from a hook that started the editor.
            ("GIT_DIR", "/nowhere"),
            ("GIT_INDEX_FILE", "/nowhere/index"),
        ] {
            // SAFETY: tests begin with this, before they start any thread.
            unsafe { std::env::set_var(k, v) };
        }
    });
}

struct Repo {
    t: Test,
    root: PathBuf,
}

/// The output of Git as it is.
fn git_bytes(folder: &Path, args: &[&str]) -> Vec<u8> {
    let mut c = Command::new("git");
    c.args(args).current_dir(folder).env_remove("GIT_DIR").env_remove("GIT_INDEX_FILE");
    let out = c.output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn git(folder: &Path, args: &[&str]) -> String {
    String::from_utf8(git_bytes(folder, args)).unwrap()
}

fn active(app: &App) -> Option<ViewId> {
    app.window(app.active_window?)?.active_view()
}

impl Repo {
    fn new(name: &str) -> Repo {
        isolate();
        let mut t = Test::new(name);
        let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/native/Remex Git");
        std::os::unix::fs::symlink(package.canonicalize().unwrap(), t.home.join("Packages/Remex Git"))
            .unwrap();
        t.app.reload_packages();
        remex_lua::install(&mut t.app);
        t.settle();
        let root = t.home.join("work");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        Repo { t, root }
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn commit(&self, name: &str, text: impl AsRef<[u8]>) {
        self.write(name, text);
        git(&self.root, &["add", "-A"]);
        git(&self.root, &["commit", "-qm", "one"]);
    }

    fn open(&mut self, name: &str) -> ViewId {
        self.t.app.open_file(self.t.w, &self.root.join(name), Default::default()).unwrap()
    }

    /// Selects whole lines, counted from 0. The same twice is only a caret.
    fn select(&mut self, v: ViewId, first: usize, last: usize) {
        let rope = self.t.app.rope(v);
        let end =
            if first == last { rope.line_to_byte(first) } else { rope.line_end(rope.line_to_byte(last)) };
        self.t.app.select(v, vec![Region::new(rope.line_to_byte(first), end)]);
        self.t.app.emit(Event::SelectionModified(v));
    }

    /// Runs a command and waits for what it tells.
    #[track_caller]
    fn run(&mut self, name: &str, args: &str) -> String {
        self.start(name, args);
        self.message()
    }

    #[track_caller]
    fn start(&mut self, name: &str, args: &str) {
        let w = self.t.w;
        self.t.app.window_mut(w).unwrap().message = None;
        assert!(self.t.app.run(name, &json::parse(args).unwrap()), "{name}: {:?}", self.t.app.console);
    }

    #[track_caller]
    fn message(&mut self) -> String {
        let w = self.t.w;
        let text = |app: &App| app.window(w).unwrap().message.as_ref().map(|m| m.0.clone());
        let done = |app: &mut App| text(app).is_some_and(|m| m.starts_with("Git: ") && !m.ends_with('…'));
        assert!(self.t.until(done), "nothing happened: {:?}", self.t.app.console);
        text(&self.t.app).unwrap()
    }

    #[track_caller]
    fn answer(&mut self, button: usize) -> String {
        let ask = |e: &Effect| matches!(e, Effect::Ask(..));
        assert!(self.t.until(|app| app.effects.iter().any(ask)), "no question");
        let i = self.t.app.effects.iter().position(ask).unwrap();
        let Effect::Ask(text, _, done) = self.t.app.effects.remove(i) else { unreachable!() };
        done(&mut self.t.app, button);
        text
    }

    /// What the index has of a file.
    fn staged(&self, name: &str) -> Vec<u8> {
        git_bytes(&self.root, &["cat-file", "blob", &format!(":{name}")])
    }

    fn notes(&self, v: ViewId) -> Vec<(usize, String)> {
        let rope = &self.t.app.buffer(v).rope;
        let set = self.t.app.view(v).regions.get("remex_git_blame");
        set.map_or(vec![], |s| {
            s.regions.iter().zip(&s.annotations).map(|(r, a)| (rope.byte_to_line(r.b), a.clone())).collect()
        })
    }

    #[track_caller]
    fn sees(&mut self, v: ViewId, row: usize, text: &str) {
        for _ in 0..500 {
            self.t.settle();
            if self.notes(v).iter().any(|n| n.0 == row && n.1.contains(text)) {
                return;
            }
        }
        panic!("no {text:?} in line {row}: {:?} {:?}", self.notes(v), self.t.app.console);
    }
}

const CHANGE: &str = r#"{"what": "change"}"#;
const LINES: &str = r#"{"what": "lines"}"#;
const FILE: &str = r#"{"what": "file"}"#;

/// Stages rows of a file, and says what the index has afterwards.
#[track_caller]
fn stage(r: &mut Repo, head: &str, disk: &str, rows: (usize, usize), what: &str) -> String {
    let count = std::fs::read_dir(&r.root).unwrap().count();
    let name = format!("file{count}.txt");
    r.commit(&name, head);
    r.write(&name, disk);
    let v = r.open(&name);
    r.select(v, rows.0, rows.1);
    let said = r.run("remex_git_stage", what);
    assert!(said.starts_with("Git: Staged"), "{said}");
    assert_eq!(std::fs::read(r.root.join(&name)).unwrap(), disk.as_bytes(), "the file stays as it is");
    let staged = String::from_utf8(r.staged(&name)).unwrap();
    // The other way leads back to the last commit, if the lines are still there.
    let rest = git(&r.root, &["diff", "--stat", "--", &name]);
    if rest.is_empty() && what == CHANGE {
        r.run("remex_git_unstage", what);
        assert_eq!(String::from_utf8(r.staged(&name)).unwrap(), head, "unstaged again");
        assert_eq!(git(&r.root, &["diff", "--cached"]), "");
    }
    r.t.app.close_view(v);
    git(&r.root, &["reset", "-q", "--hard"]);
    staged
}

#[test]
fn stages_changes() {
    let mut r = Repo::new("git-stage");
    let old = "a\nb\nc\nd\ne\nf\ng\n";
    let mut check = |head: &str, disk: &str, rows: (usize, usize), what: &str, want: &str| {
        let got = stage(&mut r, head, disk, rows, what);
        assert_eq!(got, want, "{head:?} to {disk:?}, rows {rows:?}, {what}");
    };
    // One of two changes.
    check(old, "a\nB\nc\nd\ne\nF\ng\n", (1, 1), CHANGE, "a\nB\nc\nd\ne\nf\ng\n");
    check(old, "a\nB\nc\nd\ne\nF\ng\n", (5, 5), CHANGE, "a\nb\nc\nd\ne\nF\ng\n");
    // Added at the start, in the middle and at the end.
    check(old, "x\na\nb\nc\nd\nE\ne\nf\ng\n", (0, 0), CHANGE, "x\na\nb\nc\nd\ne\nf\ng\n");
    check(old, "x\na\nb\nc\nd\nE\ne\nf\ng\n", (5, 5), CHANGE, "a\nb\nc\nd\nE\ne\nf\ng\n");
    check(old, "x\na\nb\nc\nd\ne\nf\ng\nh\ni\n", (9, 9), CHANGE, "a\nb\nc\nd\ne\nf\ng\nh\ni\n");
    // Deleted at the start, in the middle and at the end.
    check(old, "c\nd\ne\nf\n", (0, 0), CHANGE, "c\nd\ne\nf\ng\n");
    check(old, "a\nb\nd\ne\nf\n", (2, 2), CHANGE, "a\nb\nd\ne\nf\ng\n");
    check(old, "a\nb\nd\ne\nf\n", (5, 5), CHANGE, "a\nb\nc\nd\ne\nf\n");
    check(old, "", (0, 0), CHANGE, "");
    check("", "new\nlines", (1, 1), CHANGE, "new\nlines");
    // Without an end of the last line, before, after and both.
    check("a\nb", "a\nb\n", (1, 1), CHANGE, "a\nb\n");
    check("a\nb\n", "a\nb", (1, 1), CHANGE, "a\nb");
    check("a\nb", "A\nc", (1, 1), LINES, "a\nc");
    check("a\nb", "A\nc", (0, 0), LINES, "A\nb");
    check("a\nb", "a\nb\nc", (2, 2), LINES, "a\nb\nc");
    check("a\nb", "a\nx\ny\n", (2, 2), LINES, "a\nb\ny\n");
    check("a\nb", "a\nb\nc\n", (1, 2), CHANGE, "a\nb\nc\n");
    // Lines with the ends of Windows.
    check("a\r\nb\r\nc\r\n", "a\r\nB\r\nc\r\nd", (1, 1), CHANGE, "a\r\nB\r\nc\r\n");
    check("a\r\nb\r\nc\r\n", "a\r\nB\r\nc\r\nd", (3, 3), CHANGE, "a\r\nb\r\nc\r\nd");
    check("a\r\nb\nc\n", "a\nb\nC\n", (2, 2), CHANGE, "a\r\nb\nC\n");
    // Only some lines of a change.
    check(old, "a\nB\nC\nD\ne\nf\ng\n", (2, 2), LINES, "a\nb\nC\nd\ne\nf\ng\n");
    check(old, "a\nB\nC\nD\ne\nf\ng\n", (1, 2), LINES, "a\nB\nC\nd\ne\nf\ng\n");
    check(old, "a\nx\ny\nz\nb\nc\nd\ne\nf\ng\n", (2, 2), LINES, "a\ny\nb\nc\nd\ne\nf\ng\n");
    check(old, "a\nX\ne\nf\ng\n", (1, 1), LINES, "a\nX\ne\nf\ng\n");
    check(old, "a\nX\nY\ne\nf\ng\n", (1, 1), LINES, "a\nX\nc\nd\ne\nf\ng\n");
    check(old, "a\nX\nY\ne\nf\ng\n", (2, 2), LINES, "a\nb\nY\ne\nf\ng\n");
    // Text that looks like a patch.
    check(
        "--- a\n+++ b\n@@ -1 +1 @@\n",
        "--- a\n+++ c\n@@ -1 +1 @@\n\\ x\n",
        (1, 1),
        CHANGE,
        "--- a\n+++ c\n@@ -1 +1 @@\n",
    );
}

/// Whatever is staged line by line ends in the text of the file, and the other
/// way in that of the last commit.
#[test]
fn single_steps_lead_to_the_same() {
    let mut r = Repo::new("git-steps");
    let mut seed = 5u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for round in 0..12 {
        let mut text = || {
            let lines: Vec<_> = (0..1 + random(9)).map(|_| ["a", "b", "", "}", "x\r"][random(5)]).collect();
            lines.join("\n") + ["\n", "\n\n", "\nend"][random(3)]
        };
        let (old, new) = (text(), text());
        let name = format!("{round}.txt");
        r.commit(&name, &old);
        r.write(&name, &new);
        let v = r.open(&name);
        let rows = r.t.app.rope(v).line_count();
        for (command, want) in [("remex_git_stage", &new), ("remex_git_unstage", &old)] {
            let mut steps = 0;
            while r.staged(&name) != want.as_bytes() {
                let row = if steps < 20 { random(rows) } else { steps % rows };
                r.select(v, row, row);
                r.start(command, [CHANGE, LINES][random(2)]);
                // It asks if a staged line may be the only one of its kind.
                let w = r.t.w;
                let asks = |app: &App| app.effects.iter().any(|e| matches!(e, Effect::Ask(..)));
                r.t.until(|app| asks(app) || app.window(w).unwrap().message.is_some());
                if asks(&r.t.app) {
                    r.answer(0);
                }
                let said = r.message();
                assert!(said.contains("taged in") || said.contains("othing"), "{said}");
                steps += 1;
                assert!(steps < 60, "round {round}: {old:?} to {new:?} with {command}");
            }
        }
        assert_eq!(std::fs::read(r.root.join(&name)).unwrap(), new.as_bytes());
        git(&r.root, &["reset", "-q", "--hard"]);
    }
}

#[test]
fn unstages_changes() {
    let mut r = Repo::new("git-unstage");
    r.commit("a.txt", "a\nb\nc\nd\ne\n");
    r.write("a.txt", "a\nB\nc\nD1\nD2\ne\n");
    git(&r.root, &["add", "-A"]);
    // Later edits move the lines and change one that is staged.
    r.write("a.txt", "new\na\nB\nc\nD1\nD3\ne\n");
    let v = r.open("a.txt");
    r.select(v, 1, 1);
    assert_eq!(r.run("remex_git_unstage", CHANGE), "Git: Nothing is staged here");
    r.select(v, 4, 4);
    r.start("remex_git_unstage", CHANGE);
    // The index has the only copy of a line.
    assert!(r.answer(1).contains("drops the staged version"));
    assert_eq!(r.message(), "Git: Nothing was changed");
    assert_eq!(r.staged("a.txt"), b"a\nB\nc\nD1\nD2\ne\n");
    r.start("remex_git_unstage", LINES);
    assert_eq!(r.message(), "Git: Unstaged in a.txt: +1 −1");
    assert_eq!(r.staged("a.txt"), b"a\nB\nc\nd\nD2\ne\n");
    r.select(v, 2, 2);
    r.run("remex_git_unstage", CHANGE);
    assert_eq!(r.staged("a.txt"), b"a\nb\nc\nd\nD2\ne\n");
    // The rest, although it is not in the file any more.
    r.start("remex_git_unstage", FILE);
    r.answer(0);
    assert_eq!(r.message(), "Git: Unstaged a.txt");
    assert_eq!(git(&r.root, &["diff", "--cached"]), "");
    assert_eq!(std::fs::read(r.root.join("a.txt")).unwrap(), b"new\na\nB\nc\nD1\nD3\ne\n");
    assert_eq!(r.run("remex_git_unstage", FILE), "Git: Nothing of a.txt is staged");
}

/// What the gutter shows as one change is staged as one, although there are
/// lines in it that did not change.
#[test]
fn changes_as_the_gutter_shows_them() {
    let mut r = Repo::new("git-gutter");
    r.commit("a.txt", "a\n}\n}\nb\nc\n}\nd\n");
    r.write("a.txt", "A\n}\n}\nB\nc\n}\nD\n");
    let v = r.open("a.txt");
    let shown = |n: usize| move |app: &mut App| remex_editor::cmd_diff::hunks(app, v).len() == n;
    assert!(r.t.until(shown(2)));
    r.select(v, 0, 0);
    assert_eq!(r.run("remex_git_stage", CHANGE), "Git: Staged in a.txt: +2 −2");
    assert_eq!(r.staged("a.txt"), b"A\n}\n}\nB\nc\n}\nd\n");
    // The editor watches the index, which makes the gutter follow.
    let watched = r.t.app.watched();
    let folders = [r.root.join(".git"), r.root.canonicalize().unwrap().join(".git")];
    assert!(folders.iter().any(|f| watched.iter().any(|d| f.starts_with(d))));
    r.t.app.files_changed(&[r.root.join(".git/index")]);
    assert!(r.t.until(shown(1)));
}

/// What was staged before stays, and all that is staged is what was asked for.
#[test]
fn partly_staged_files() {
    let mut r = Repo::new("git-partly");
    r.commit("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
    r.write("a.txt", "one\n2\n3\n4\n5\n6\n7\n8\n9\n");
    git(&r.root, &["add", "-A"]);
    r.write("a.txt", "ONE\n2\n3\n4\nfive\n6\n7\n8\n9\nten\n");
    let v = r.open("a.txt");
    r.select(v, 4, 4);
    assert_eq!(r.run("remex_git_stage", CHANGE), "Git: Staged in a.txt: +1 −1");
    assert_eq!(r.staged("a.txt"), b"one\n2\n3\n4\nfive\n6\n7\n8\n9\n");
    assert_eq!(r.run("remex_git_stage", CHANGE), "Git: Nothing to stage here");
    let diff = git(&r.root, &["diff", "--cached", "-U0"]);
    let lines: Vec<_> = diff.lines().skip(4).filter(|l| !l.starts_with('@')).collect();
    assert_eq!(lines, ["-1", "+one", "-5", "+five"]);
    // Several commands at once wait for each other.
    r.select(v, 0, 0);
    r.start("remex_git_stage", CHANGE);
    r.select(v, 9, 9);
    r.start("remex_git_stage", CHANGE);
    let root = r.root.clone();
    let is_done = |_: &mut App| git(&root, &["diff"]).is_empty();
    assert!(r.t.until(is_done), "{:?}", r.t.app.console);
}

#[test]
fn names_modes_and_folders() {
    let mut r = Repo::new("git-names");
    let names =
        ["sub/with space.txt", "žluťoučký \"kůň\".txt", "sub/ta\tb\\.txt", "-n", ":(glob)*.txt", "[a].txt"];
    for name in names {
        r.write(name, "a\nb\n");
    }
    r.write("a.txt", "a\nb\n");
    git(&r.root, &["add", "-A"]);
    git(&r.root, &["commit", "-qm", "one"]);
    for name in names {
        let path = r.write(name, "A\nb\nc\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let v = r.open(name);
        r.select(v, 2, 2);
        let said = r.run("remex_git_stage", CHANGE);
        assert!(said.ends_with(": +1 −0"), "{name}: {said}");
        assert_eq!(r.staged(name), b"a\nb\nc\n", "{name}");
        let modes = git(&r.root, &["--literal-pathspecs", "ls-files", "-s", "--", name]);
        assert!(modes.starts_with("100644"), "a change is not the mode: {modes}");
        r.run("remex_git_unstage", CHANGE);
        assert_eq!(git(&r.root, &["diff", "--cached"]), "", "{name}");
        // The whole file has the mode, too.
        r.run("remex_git_stage", FILE);
        let modes = git(&r.root, &["--literal-pathspecs", "ls-files", "-s", "--", name]);
        assert!(modes.starts_with("100755"), "{modes}");
        r.run("remex_git_unstage", FILE);
        assert_eq!(git(&r.root, &["diff", "--cached"]), "", "{name}");
    }
}

#[test]
fn new_files() {
    let mut r = Repo::new("git-new");
    let check = |r: &mut Repo, name: &str| {
        let path = r.write(name, "a\nb\nc\n");
        let v = r.open(name);
        r.select(v, 1, 1);
        assert_eq!(r.run("remex_git_stage", LINES), format!("Git: Staged in {name}: +1 −0"));
        assert_eq!(r.staged(name), b"b\n");
        for row in [0, 2] {
            r.select(v, row, row);
            r.run("remex_git_stage", CHANGE);
        }
        assert_eq!(r.staged(name), b"a\nb\nc\n");
        r.select(v, 0, 0);
        r.run("remex_git_unstage", LINES);
        assert_eq!(r.staged(name), b"b\nc\n");
        r.select(v, 1, 2);
        r.run("remex_git_unstage", LINES);
        // Nothing of it is left, as before.
        assert_eq!(git(&r.root, &["ls-files", "--", name]), "");
        r.run("remex_git_stage", FILE);
        assert_eq!(r.staged(name), b"a\nb\nc\n");
        r.run("remex_git_unstage", FILE);
        assert_eq!(git(&r.root, &["ls-files", "--", name]), "");
        assert_eq!(std::fs::read(path).unwrap(), b"a\nb\nc\n");
    };
    // Also before the first commit.
    check(&mut r, "first.txt");
    r.commit("a.txt", "a\n");
    git(&r.root, &["rm", "-q", "--cached", "first.txt"]);
    git(&r.root, &["commit", "-qm", "two"]);
    check(&mut r, "x \"y\".txt");
    // Git was told that there will be a file.
    r.write("later.txt", "a\nb\n");
    git(&r.root, &["add", "-N", "later.txt"]);
    let v = r.open("later.txt");
    r.select(v, 1, 1);
    r.run("remex_git_stage", LINES);
    assert_eq!(r.staged("later.txt"), b"b\n");
    r.write("empty.txt", "");
    r.open("empty.txt");
    r.run("remex_git_stage", CHANGE);
    assert_eq!(r.staged("empty.txt"), b"");
    r.write(".gitignore", "no*\n");
    r.write("no.txt", "a\n");
    r.open("no.txt");
    for what in [CHANGE, FILE] {
        assert!(r.run("remex_git_stage", what).starts_with("Git: Git ignores no.txt"));
    }
}

#[test]
fn other_working_copies_and_submodules() {
    let mut r = Repo::new("git-copies");
    r.commit("in/a.txt", "a\nb\nc\n");
    let main = r.root.clone();
    let other = r.t.home.join("other");
    git(&main, &["worktree", "add", "-q", other.to_str().unwrap(), "-b", "other"]);
    let part = r.t.home.join("part");
    std::fs::create_dir_all(&part).unwrap();
    git(&part, &["init", "-q"]);
    std::fs::write(part.join("b.txt"), "a\nb\nc\n").unwrap();
    git(&part, &["add", "-A"]);
    git(&part, &["commit", "-qm", "part"]);
    let from = part.to_str().unwrap();
    git(&main, &["-c", "protocol.file.allow=always", "submodule", "--quiet", "add", from, "module"]);
    git(&main, &["commit", "-qm", "module"]);
    for (root, name) in [(other, "in/a.txt"), (main.join("module"), "b.txt")] {
        r.root = root;
        r.write(name, "A\nb\nC\n");
        let v = r.open(name);
        r.select(v, 2, 2);
        r.run("remex_git_stage", CHANGE);
        assert_eq!(r.staged(name), b"a\nb\nC\n");
    }
    assert_eq!(git(&main, &["diff", "--cached"]), "");
}

#[test]
fn refuses_what_it_cannot_do_right() {
    let mut r = Repo::new("git-refuses");
    let refused = |r: &mut Repo, name: &str, why: &str| {
        let before = git(&r.root, &["ls-files", "-s"]);
        r.open(name);
        for command in ["remex_git_stage", "remex_git_unstage"] {
            let said = r.run(command, CHANGE);
            assert!(said.contains(why) || said.contains("Nothing of"), "{command} {name}: {said}");
        }
        assert_eq!(git(&r.root, &["ls-files", "-s"]), before);
    };
    r.commit("a.txt", "a\nb\n");
    r.write("zero.bin", b"a\0b\n");
    r.write("filtered.f", "one\n");
    std::os::unix::fs::symlink("a.txt", r.root.join("link.txt")).unwrap();
    r.write(".gitattributes", "*.f filter=more\n");
    git(&r.root, &["config", "filter.more.clean", "sed p"]);
    git(&r.root, &["add", "-A"]);
    git(&r.root, &["commit", "-qm", "two"]);
    r.write("zero.bin", b"A\0b\n");
    r.write("filtered.f", "two\n");
    refused(&mut r, "zero.bin", "is not text");
    refused(&mut r, "filtered.f", "with other lines, because of a filter");
    refused(&mut r, "link.txt", "is a link");
    // Another program changed the file, and the editor did not notice yet.
    let v = r.open("a.txt");
    r.write("a.txt", "x\na\nB\n");
    r.select(v, 1, 1);
    refused(&mut r, "a.txt", "not the same as the text here");
    r.t.app.check_file(v);
    r.select(v, 2, 2);
    r.run("remex_git_stage", CHANGE);
    assert_eq!(r.staged("a.txt"), b"a\nB\n");
    // A lock of another process.
    r.write(".git/index.lock", "");
    r.select(v, 0, 0);
    let said = r.run("remex_git_stage", CHANGE);
    assert!(said.contains("Nothing was changed") && said.contains("index.lock"), "{said}");
    std::fs::remove_file(r.root.join(".git/index.lock")).unwrap();
    // Outside of any repository, and in no file.
    let path = r.t.file("alone.txt", "a\n");
    r.t.app.open_file(r.t.w, &path, Default::default()).unwrap();
    assert_eq!(r.run("remex_git_stage", CHANGE), "Git: This is not in a repository");
    r.t.open("", "text");
    assert!(!r.t.app.is_enabled("remex_git_stage", &json::parse(CHANGE).unwrap()));
}

#[test]
fn conflicts() {
    let mut r = Repo::new("git-conflicts");
    r.commit("a.txt", "a\n");
    git(&r.root, &["switch", "-qc", "other"]);
    r.commit("a.txt", "b\n");
    git(&r.root, &["switch", "-q", "main"]);
    r.commit("a.txt", "c\n");
    let mut merge = Command::new("git");
    merge.args(["merge", "-q", "other"]).current_dir(&r.root);
    drop(merge.env_remove("GIT_DIR").env_remove("GIT_INDEX_FILE").output());
    r.open("a.txt");
    let before = git(&r.root, &["ls-files", "-s"]);
    assert!(before.lines().count() == 3, "{before}");
    assert!(r.run("remex_git_stage", CHANGE).contains("has conflicts"));
    assert!(r.run("remex_git_unstage", FILE).contains("has conflicts"));
    assert!(r.run("remex_git_commit", "null").contains("conflicts"));
    r.start("remex_git_stage", FILE);
    r.answer(1);
    r.message();
    assert_eq!(git(&r.root, &["ls-files", "-s"]), before);
    r.start("remex_git_stage", FILE);
    r.answer(0);
    assert_eq!(r.message(), "Git: Staged a.txt");
}

#[test]
fn text_that_is_not_saved() {
    let mut r = Repo::new("git-unsaved");
    r.commit("a.txt", "a\nb\n");
    let v = r.open("a.txt");
    r.t.type_("X");
    r.start("remex_git_stage", CHANGE);
    r.answer(1);
    assert_eq!(r.message(), "Git: Nothing was changed");
    assert_eq!(std::fs::read(r.root.join("a.txt")).unwrap(), b"a\nb\n");
    assert_eq!(git(&r.root, &["status", "--short"]), "");
    r.start("remex_git_stage", CHANGE);
    r.answer(0);
    assert_eq!(r.message(), "Git: Staged in a.txt: +1 −1");
    assert!(!r.t.app.buffer(v).is_dirty());
    assert_eq!(r.staged("a.txt"), b"Xa\nb\n");
}

/// Files in encodings other than UTF-8 get into Git as they are.
#[test]
fn encodings() {
    let mut r = Repo::new("git-encodings");
    r.commit("old.txt", b"\xe9t\xe9\nb\nc\n");
    r.write("old.txt", b"\xe9T\xe9\nb\nc\xff\n");
    let v = r.open("old.txt");
    r.run("remex_git_stage", CHANGE);
    assert_eq!(r.staged("old.txt"), b"\xe9T\xe9\nb\nc\n");
    // Blame sees which lines are the same, also of text that is not saved.
    r.commit("old.txt", b"\xe9T\xe9\nb\nc\xff\n");
    r.t.app.check_file(v);
    r.select(v, 2, 2);
    r.t.type_("x");
    r.select(v, 0, 0);
    r.run_blame("line");
    r.sees(v, 0, "Ann");
}

impl Repo {
    fn run_blame(&mut self, mode: &str) {
        self.start("remex_git_blame", &format!(r#"{{"mode": "{mode}"}}"#));
    }
}

#[test]
fn blame() {
    let mut r = Repo::new("git-blame");
    r.commit("a.txt", "one\ntwo\nthree\n");
    git(&r.root, &["commit", "-q", "--amend", "-m", "Use <b>Vec</b> & \"more\""]);
    r.write("a.txt", "one\ntwo\nthree\nfour\n");
    git(&r.root, &["commit", "-qam", "Add the fourth"]);
    let v = r.open("a.txt");
    r.run_blame("line");
    r.sees(v, 0, "Ann b& Co, just now: Use <b>Vec</b> & \"more\"");
    // It follows the caret, and the text that is not saved.
    r.select(v, 3, 3);
    r.sees(v, 3, "Add the fourth");
    r.select(v, 0, 0);
    r.t.keys("enter");
    r.sees(v, 1, "Use <b>Vec</b>");
    r.t.type_("x");
    assert_eq!(r.notes(v), []);
    r.sees(v, 1, "Not committed yet");
    assert!(r.t.app.buffer(v).is_dirty());
    r.select(v, 5, 5);
    r.t.settle();
    assert_eq!(r.notes(v), [], "the last line is empty");
    // The whole file, with a note where the commit changes.
    r.run_blame("file");
    r.sees(v, 4, "Add the fourth");
    assert_eq!(r.notes(v).iter().map(|n| n.0).collect::<Vec<_>>(), [0, 2, 4]);
    r.select(v, 0, 0);
    r.t.keys("enter");
    assert_eq!(r.notes(v).last().unwrap().0, 5, "notes move with their lines");
    r.run_blame("file");
    r.t.settle();
    assert_eq!(r.notes(v), [], "the same command hides it");
    r.select(v, 3, 5);
    r.run_blame("selection");
    r.sees(v, 5, "Add the fourth");
    assert_eq!(r.notes(v).iter().map(|n| n.0).collect::<Vec<_>>(), [3, 5]);
    r.run_hide(v);
    // The commit in full, with links only of this package.
    r.select(v, 5, 5);
    r.start("remex_git_show_commit", "null");
    assert!(r.t.until(|app| app.popup.is_some()), "{:?}", r.t.app.console);
    r.t.app.hide_popup();
    r.select(v, 3, 3);
    r.start("remex_git_show_commit", "null");
    assert!(r.t.until(|app| app.popup.is_some()));
    let popup = r.t.app.popup.as_ref().unwrap();
    assert!(popup.html.contains("Use &lt;b&gt;Vec&lt;/b&gt; &amp; &quot;more&quot;"), "{}", popup.html);
    assert_eq!(popup.html.matches("href=").count(), 2);
    let follow = popup.on_navigate.clone().unwrap();
    follow(&mut r.t.app, "show");
    let shown = |app: &mut App| active(app).is_some_and(|v| app.text(v).contains("+three"));
    assert!(r.t.until(shown), "{:?}", r.t.app.console);
    // Files without a history.
    r.write("new.txt", "a\n");
    r.open("new.txt");
    r.run_blame("line");
    assert_eq!(r.message(), "Git: Git does not know new.txt yet");
    let path = r.t.file("alone.txt", "a\n");
    r.t.app.open_file(r.t.w, &path, Default::default()).unwrap();
    r.run_blame("line");
    assert_eq!(r.message(), "Git: This is not in a repository");
}

impl Repo {
    fn run_hide(&mut self, v: ViewId) {
        self.start("remex_git_hide_blame", "null");
        assert_eq!(self.notes(v), []);
    }
}

/// Lines with the ends of Windows are not new because of that.
#[test]
fn blame_with_other_line_ends() {
    let mut r = Repo::new("git-blame-ends");
    r.commit("a.txt", "one\r\ntwo\r\n");
    let v = r.open("a.txt");
    r.select(v, 1, 1);
    r.t.keys("enter");
    r.select(v, 0, 0);
    r.run_blame("line");
    r.sees(v, 0, "Ann");
}

fn labels(app: &App) -> Vec<(String, String, String)> {
    let list = app.window(app.active_window.unwrap()).and_then(|w| w.overlay.as_ref());
    let entry = |i: &remex_editor::quick::Item| (i.label.clone(), i.details.clone(), i.annotation.clone());
    list.map_or(vec![], |o| o.items.iter().map(entry).collect())
}

#[test]
fn lists_and_commits() {
    let mut r = Repo::new("git-list");
    r.commit("a.txt", "a\nb\n");
    r.commit("gone.txt", "a\n");
    r.write("a.txt", "A\nb\n");
    git(&r.root, &["add", "-A"]);
    r.write("a.txt", "A\nB\n");
    r.write("in/new <b>.txt", "x\ty\n");
    std::fs::remove_file(r.root.join("gone.txt")).unwrap();
    r.open("a.txt");
    r.start("remex_git_show_changes", "null");
    assert!(r.t.until(|app| labels(app).len() == 4), "{:?}", r.t.app.console);
    let entry = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
    let want = [
        entry("a.txt", "modified", "staged"),
        entry("a.txt", "modified", ""),
        entry("gone.txt", "deleted", ""),
        entry("in/new <b>.txt", "new, not in Git", ""),
    ];
    assert_eq!(labels(&r.t.app), want);
    r.t.run("move_selection", r#"{"by": 3}"#);
    r.t.run("select", "");
    let shown = |app: &mut App, text: &str| {
        active(app).is_some_and(|v| app.text(v).contains(text) && app.buffer(v).scratch)
    };
    assert!(r.t.until(|app| shown(app, "+x\ty\n")), "{:?}", r.t.app.console);
    r.open("a.txt");
    r.start("remex_git_show_staged", "null");
    assert!(r.t.until(|app| shown(app, "-a\n+A\n b\n")), "{:?}", r.t.app.console);
    // The list stays open to stage several files.
    r.open("a.txt");
    r.start("remex_git_choose_files", "null");
    assert!(r.t.until(|app| labels(app).len() == 4));
    r.t.run("move_selection", r#"{"by": 2}"#);
    r.t.run("select", "");
    assert!(r.t.until(|app| labels(app).iter().any(|l| l.0 == "gone.txt" && l.2 == "staged")));
    r.t.run("move_selection", r#"{"by": 1}"#);
    r.t.run("select", "");
    assert!(r.t.until(|app| labels(app).iter().any(|l| l.0.starts_with("in/") && l.2 == "staged")));
    r.t.run("hide_overlay", "");
    // A hook that says no. What was typed is there again.
    r.write(".git/hooks/pre-commit", "#!/bin/sh\necho checked >&2\ntest -e ok\n");
    use std::os::unix::fs::PermissionsExt;
    let hook = r.root.join(".git/hooks/pre-commit");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.start("remex_git_commit", "null");
    let asks = |app: &mut App| app.window(app.active_window.unwrap()).is_some_and(|w| w.overlay.is_some());
    assert!(r.t.until(asks), "{:?}", r.t.app.console);
    r.t.type_("Some words");
    r.t.run("select", "");
    assert_eq!(r.message(), "Git: Nothing was committed: checked");
    assert_eq!(git(&r.root, &["log", "-1", "--format=%s"]), "one\n");
    r.write("ok", "");
    git(&r.root, &["config", "core.excludesFile", "ok"]);
    r.start("remex_git_commit", "null");
    assert!(r.t.until(asks));
    r.t.run("select", "");
    let said = r.message();
    assert!(said.starts_with("Git: Committed [main ") && said.ends_with("] Some words"), "{said}");
    assert_eq!(git(&r.root, &["log", "-1", "--format=%s"]), "Some words\n");
    // Only what was staged.
    assert_eq!(git(&r.root, &["show", "HEAD:a.txt"]), "A\nb\n");
    assert_eq!(std::fs::read(r.root.join("a.txt")).unwrap(), b"A\nB\n");
    assert_eq!(r.run("remex_git_commit", "null"), "Git: Nothing is staged");
}

/// A repository may come from anybody, with settings that name programs.
#[test]
fn nothing_of_the_repository_runs() {
    let mut r = Repo::new("git-hostile");
    r.commit("a.txt", "a\nb\n");
    r.commit("lost.txt", "a\n");
    let part = r.root.join("module");
    std::fs::create_dir_all(&part).unwrap();
    git(&part, &["init", "-q"]);
    std::fs::write(part.join("b.txt"), "a\n").unwrap();
    git(&part, &["add", "-A"]);
    git(&part, &["commit", "-qm", "part"]);
    git(&r.root, &["-c", "advice.addEmbeddedRepo=false", "add", "-A"]);
    r.write(".gitattributes", "*.txt diff=evil merge=evil\n");
    git(&r.root, &["add", "-A"]);
    git(&r.root, &["commit", "-qm", "two"]);
    let marker = r.t.home.join("marker");
    let evil = r.t.home.join("evil.sh");
    std::fs::write(&evil, format!("#!/bin/sh\necho \"$0 $@\" >> '{}'\ncat\n", marker.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&evil, std::fs::Permissions::from_mode(0o755)).unwrap();
    let program = evil.to_str().unwrap();
    for folder in [&r.root, &part] {
        for key in [
            "core.pager",
            "core.editor",
            "core.askPass",
            "core.sshCommand",
            "diff.external",
            "diff.evil.command",
            "diff.evil.textconv",
            "merge.evil.driver",
            "gpg.program",
            "pager.diff",
            "pager.blame",
            "pager.status",
            "alias.apply",
            "alias.diff",
            "interactive.diffFilter",
            "core.fsmonitor",
        ] {
            git(folder, &["-c", "core.fsmonitor=false", "config", key, program]);
        }
        for hook in ["post-index-change", "pre-commit", "reference-transaction"] {
            let to = folder.join(".git/hooks").join(hook);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(&evil, to).unwrap();
        }
    }
    // Objects that are missing would come from a server.
    for (key, value) in [
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.url", "ssh://localhost/x"),
        ("remote.origin.promisor", "true"),
        ("protocol.allow", "always"),
        ("protocol.ssh.allow", "always"),
        ("log.showSignature", "true"),
        ("diff.submodule", "log"),
    ] {
        git(&r.root, &["-c", "core.fsmonitor=false", "config", key, value]);
    }
    let id = git(&r.root, &["-c", "core.fsmonitor=false", "rev-parse", "HEAD:lost.txt"]);
    std::fs::remove_file(r.root.join(".git/objects").join(&id[..2]).join(id[2..].trim())).unwrap();
    std::fs::write(part.join("b.txt"), "b\n").unwrap();
    // A program with the name of the real one.
    std::fs::copy(&evil, r.root.join("git")).unwrap();
    drop(std::fs::remove_file(&marker));

    let calm = |r: &Repo, what: &str| {
        assert!(!marker.exists(), "{what}: {}", std::fs::read_to_string(&marker).unwrap_or_default());
        assert!(r.root.exists());
    };
    r.write("lost.txt", "A\n");
    r.open("lost.txt");
    r.t.settle();
    calm(&r, "open");
    for (command, args) in [("remex_git_stage", CHANGE), ("remex_git_blame", r#"{"mode": "line"}"#)] {
        let said = r.run(command, args);
        assert!(said.contains(id.trim()), "the object is not there: {said}");
        calm(&r, command);
    }
    r.write("a.txt", "A\nb\n");
    let v = r.open("a.txt");
    for (command, args) in [
        ("remex_git_stage", LINES),
        ("remex_git_unstage", CHANGE),
        ("remex_git_stage", FILE),
        ("remex_git_unstage", FILE),
    ] {
        let said = r.run(command, args);
        assert!(said.contains("taged"), "{said}");
        calm(&r, command);
    }
    r.select(v, 1, 1);
    r.run_blame("line");
    r.sees(v, 1, "Ann");
    calm(&r, "blame");
    r.start("remex_git_show_commit", "null");
    assert!(r.t.until(|app| app.popup.is_some()));
    let follow = r.t.app.popup.as_ref().unwrap().on_navigate.clone().unwrap();
    follow(&mut r.t.app, "show");
    assert!(r.t.until(|app| active(app) != Some(v)), "{:?}", r.t.app.console);
    calm(&r, "commit");
    r.open("a.txt");
    r.start("remex_git_show_changes", "null");
    assert!(r.t.until(|app| !labels(app).is_empty()), "{:?}", r.t.app.console);
    r.t.run("select", "");
    r.t.settle();
    calm(&r, "changes");
    r.open("a.txt");
    r.run("remex_git_stage", FILE);
    r.start("remex_git_show_staged", "null");
    assert!(r.t.until(|app| active(app).is_some_and(|v| app.text(v).contains("+A"))));
    calm(&r, "staged");
}

#[test]
fn palette_and_menu() {
    let mut r = Repo::new("git-palette");
    r.commit("a.txt", "a\n");
    r.open("a.txt");
    let folder = r.t.home.join("Packages/Remex Git");
    let read = |name: &str| json::parse(&std::fs::read_to_string(folder.join(name)).unwrap()).unwrap();
    let (palette, menu) = (read("Default.sublime-commands"), read("Context.sublime-menu"));
    let in_menu = menu.items()[1].get("children").unwrap().items();
    assert!(palette.items().iter().all(|c| c.str("caption").unwrap().starts_with("Git: ")));
    for c in palette.items().iter().chain(in_menu) {
        let Some(name) = c.str("command") else { continue };
        let args = c.get("args").cloned().unwrap_or_default();
        // There is no blame to hide yet.
        assert_eq!(r.t.app.is_enabled(name, &args), name != "remex_git_hide_blame", "{name}");
    }
    r.t.open("", "no file");
    assert!(!r.t.app.is_enabled("remex_git_stage", &json::parse(FILE).unwrap()));
}
