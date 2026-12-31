//! An editor without a screen, driven by key names like a user would.
#![allow(dead_code)]

use remex_config::{Settings, Value, json};
use remex_editor::context::{KeyPress, KeyResult};
use remex_editor::keymap::{Key, mods};
use remex_editor::layout::{Grid, Measure};
use remex_editor::prefs::{Bundle, Paths, Prefs};
use remex_editor::{App, Platform, Region, ViewId, WindowId};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Fake {
    clipboard: RefCell<String>,
}

impl Platform for Fake {
    fn measure(&self, _: &Settings) -> Rc<dyn Measure> {
        Rc::new(Grid(10.0, 20.0))
    }
    fn clipboard(&self) -> Option<String> {
        Some(self.clipboard.borrow().clone())
    }
    fn set_clipboard(&self, text: &str) {
        *self.clipboard.borrow_mut() = text.to_owned();
    }
    /// All words with `zz` are misspelled.
    fn check_spelling(&self, texts: Vec<String>, _: Option<String>, done: remex_editor::spell::Checked) {
        std::thread::spawn(move || {
            let find = |t: &String| {
                let word = |w: &str| {
                    let at = w.as_ptr() as usize - t.as_ptr() as usize;
                    w.contains("zz").then_some(at..at + w.len())
                };
                t.split(|c: char| !c.is_alphabetic()).filter_map(word).collect()
            };
            done(texts.iter().map(find).collect());
        });
    }
    fn suggest_spelling(&self, word: &str, _: Option<String>) -> Vec<String> {
        vec![word.replace("zz", "z")]
    }
    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(|| {})
    }
}

pub struct Test {
    pub app: App,
    pub home: PathBuf,
    pub w: WindowId,
}

impl Drop for Test {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.home));
    }
}

fn link_packages(home: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    let to = home.join("Packages");
    std::fs::create_dir_all(to.join("User")).unwrap();
    for dir in ["vendor", "core"] {
        for e in std::fs::read_dir(root.join(dir)).unwrap().flatten().filter(|e| e.path().is_dir()) {
            #[cfg(unix)]
            std::os::unix::fs::symlink(e.path().canonicalize().unwrap(), to.join(e.file_name())).unwrap();
        }
    }
}

pub fn app_in(home: &Path) -> App {
    App::new(Prefs::load(Paths { root: home.to_owned() }, Bundle::default()), Box::new(Fake::default()))
}

impl Test {
    pub fn new(name: &str) -> Test {
        let home = std::env::temp_dir().join(format!("remex-test-{}-{name}", std::process::id()));
        drop(std::fs::remove_dir_all(&home));
        link_packages(&home);
        let mut app = app_in(&home);
        app.load_metadata();
        let w = app.new_window();
        let mut t = Test { app, home, w };
        assert!(t.until(|a| !a.prefs.metadata.is_empty()), "metadata is loaded");
        t
    }

    /// A tab with a syntax and text, where `|` marks carets and `«a»` text
    /// that is selected.
    pub fn open(&mut self, syntax: &str, text: &str) -> ViewId {
        let v = self.app.new_file(self.w);
        if !syntax.is_empty() {
            let path = self.app.prefs.syntaxes.syntaxes().iter().find(|s| s.name == syntax);
            let path = path.unwrap_or_else(|| panic!("no syntax {syntax}")).path.clone();
            self.app.set_syntax(v, &path);
        }
        self.set(v, text);
        let view = self.app.view_mut(v);
        view.size = (800.0, 600.0);
        v
    }

    pub fn set(&mut self, v: ViewId, marked: &str) {
        let (mut text, mut regions, mut start) = (String::new(), vec![], 0);
        for c in marked.chars() {
            match c {
                '|' => regions.push(Region::caret(text.len())),
                '«' => start = text.len(),
                '»' => regions.push(Region::new(start, text.len())),
                c => text.push(c),
            }
        }
        self.app.set_text(v, &text);
        self.app.select(v, if regions.is_empty() { vec![Region::caret(0)] } else { regions });
    }

    /// The text with marks for the selection.
    pub fn shown(&self) -> String {
        let v = self.app.focused_view().unwrap();
        let mut text = self.app.text(v);
        for r in self.app.view(v).selection.iter().rev() {
            if r.is_empty() {
                text.insert(r.b, '|');
            } else {
                text.insert(r.end(), '»');
                text.insert(r.begin(), '«');
            }
        }
        text
    }

    #[track_caller]
    pub fn expect(&self, marked: &str) {
        assert_eq!(self.shown(), marked);
    }

    /// Presses keys separated by blanks, such as `ctrl+k ctrl+b`.
    pub fn keys(&mut self, keys: &str) {
        for k in keys.split(' ') {
            let key = Key::parse(k).unwrap();
            let one = key.name.chars().count() == 1;
            let text = match key.name.as_str() {
                n if one && key.mods & (mods::SUPER | mods::CTRL) == 0 => n.to_owned(),
                _ => String::new(),
            };
            let press = KeyPress { key, text, digit: None };
            if self.app.key_press(self.w, &press) == KeyResult::Unhandled {
                assert!(!press.text.is_empty(), "nothing is bound to {k}");
                self.app.type_text(self.w, &press.text);
            }
            self.w = self.app.active_window.unwrap_or(self.w);
        }
    }

    pub fn type_(&mut self, text: &str) {
        for c in text.chars() {
            let name = match c {
                ' ' => "space".to_owned(),
                '\n' => "enter".to_owned(),
                '\t' => "tab".to_owned(),
                c => c.to_string(),
            };
            let shown = if matches!(c, '\n' | '\t') { String::new() } else { c.to_string() };
            let press = KeyPress { key: Key::new(0, &name), text: shown, digit: None };
            if self.app.key_press(self.w, &press) == KeyResult::Unhandled {
                self.app.type_text(self.w, &c.to_string());
            }
        }
    }

    pub fn run(&mut self, name: &str, args: &str) {
        let args = if args.is_empty() { Value::Null } else { json::parse(args).unwrap() };
        assert!(self.app.run(name, &args), "{name} did not run");
    }

    /// Runs background results until `done`, or gives up.
    pub fn until(&mut self, mut done: impl FnMut(&mut App) -> bool) -> bool {
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(5) {
            self.app.run_tasks();
            if done(&mut self.app) {
                return true;
            }
            self.app.wait(Duration::from_millis(5));
        }
        false
    }

    pub fn settle(&mut self) {
        for _ in 0..3 {
            self.app.wait(Duration::from_millis(20));
            self.app.run_tasks();
        }
    }

    pub fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.home.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}
