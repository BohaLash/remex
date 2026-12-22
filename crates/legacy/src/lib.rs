//! Optional support for plugins that were written for Sublime Text.
//!
//! They need Python, which does not come with the editor. Once the user has
//! installed it, a separate process runs the plugins and talks to the editor
//! through pipes, as described in `python/remex_host.py`. Without such
//! plugins no process is started.

pub mod install;
mod sha256;

use remex_config::{Value, json};
use remex_editor::api::{self, Callbacks};
use remex_editor::keymap::{Condition, Op};
use remex_editor::plugin::{Event, PluginHost};
use remex_editor::{App, Effect, ViewId, WindowId, complete};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

const FILES: &[(&str, &str)] = &[
    ("remex_host.py", include_str!("../python/remex_host.py")),
    ("sublime.py", include_str!("../python/sublime.py")),
    ("sublime_plugin.py", include_str!("../python/sublime_plugin.py")),
    ("sublime_api.py", include_str!("../python/sublime_api.py")),
    ("sublime_types.py", include_str!("../python/sublime_types.py")),
    ("libraries/certifi.py", include_str!("../python/libraries/certifi.py")),
    ("fallback/package_control/__init__.py", include_str!("../python/fallback/package_control/__init__.py")),
    ("fallback/package_control/events.py", include_str!("../python/fallback/package_control/events.py")),
    ("Default/__init__.py", include_str!("../python/Default/__init__.py")),
    ("Default/exec.py", include_str!("../python/Default/exec.py")),
    ("Default/history_list.py", include_str!("../python/Default/history_list.py")),
    ("Default/indentation.py", include_str!("../python/Default/indentation.py")),
    ("Default/open_context_url.py", include_str!("../python/Default/open_context_url.py")),
    ("Default/paste_from_history.py", include_str!("../python/Default/paste_from_history.py")),
    ("Default/send2trash.py", include_str!("../python/Default/send2trash.py")),
    ("Default/side_bar.py", include_str!("../python/Default/side_bar.py")),
    ("Default/sort.py", include_str!("../python/Default/sort.py")),
];

/// The editor does not wait longer for a plugin.
const PATIENCE: Duration = Duration::from_secs(5);

/// What plugins may be told about a changed text at once.
const MAX_CHANGES: usize = 1000;

thread_local! {
    static HOST: RefCell<Weak<Host>> = const { RefCell::new(Weak::new()) };
}

struct Process {
    child: Child,
    input: ChildStdin,
    messages: Receiver<Value>,
    /// The main thread is taking messages right now, so it needs no wakeup.
    waiting: Arc<AtomicBool>,
}

struct Plugin {
    kind: String,
    /// It knows itself whether it is enabled.
    asks: bool,
}

pub struct Host {
    process: RefCell<Option<Process>>,
    /// Where Python is, for tests and for people with their own.
    python: RefCell<Option<PathBuf>>,
    commands: RefCell<HashMap<String, Plugin>>,
    events: RefCell<HashSet<String>>,
    loaded: RefCell<Vec<String>>,
    /// Results of requests that ended while another one was waited for.
    done: RefCell<HashMap<i64, Value>>,
    next: Cell<i64>,
    /// Dialogs that plugins wait for. The editor must not wait meanwhile.
    dialogs: Cell<usize>,
    me: Weak<Host>,
}

/// Is the optional support there?
pub fn python(app: &App) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("REMEX_PYTHON") {
        return Some(p.into());
    }
    let p = install::folder(app).join("python/bin/python3");
    p.is_file().then_some(p)
}

/// Names of the packages that have plugins in Python.
pub fn packages(app: &App) -> Vec<String> {
    let ignored = app.prefs.global().strings("ignored_packages");
    let mut out: Vec<String> = Vec::new();
    for m in modules(app) {
        let package = m.split('.').next().unwrap_or("");
        if !ignored.iter().any(|i| i == package) && out.last().is_none_or(|l| l != package) {
            out.push(package.to_owned());
        }
    }
    out
}

/// Files that are plugins, as names of modules.
fn modules(app: &App) -> Vec<String> {
    let ignored = app.prefs.global().strings("ignored_packages");
    let files = app.prefs.packages.with_extension("py").into_iter();
    files
        .filter_map(|p| module(&p))
        .filter(|m| !ignored.iter().any(|i| m.split('.').next() == Some(i)))
        .collect()
}

fn module(path: &str) -> Option<String> {
    let (package, file) = path.strip_prefix("Packages/")?.strip_suffix(".py")?.split_once('/')?;
    (!file.contains(['/', '.']) && !package.contains('.')).then(|| format!("{package}.{file}"))
}

/// Plugins look for the default packages next to the program. This makes a
/// folder that is like that, with a link to the real program.
fn program(app: &App) -> std::io::Result<PathBuf> {
    // As on a Mac: some also start `subl`, which they find from here.
    let root = install::folder(app).join("app");
    let folder = root.join("MacOS");
    let link = folder.join("remex");
    let real = std::env::current_exe()?;
    let changed = std::fs::metadata(&real)?.modified()?;
    if std::fs::read_link(&link).ok().as_ref() == Some(&real)
        && std::fs::metadata(folder.join("Packages")).and_then(|m| m.modified()).is_ok_and(|m| m >= changed)
    {
        return Ok(link);
    }
    drop(std::fs::remove_dir_all(&root));
    let packages = folder.join("Packages");
    std::fs::create_dir_all(&packages)?;
    if let Some(bundle) = &app.prefs.bundle.packages {
        let mut all: std::collections::BTreeMap<&str, Vec<(String, Vec<u8>)>> = Default::default();
        for path in bundle.names() {
            let (Some((package, file)), Some(bytes)) = (path.split_once('/'), bundle.read(path)) else {
                continue;
            };
            all.entry(package).or_default().push((file.to_owned(), bytes));
        }
        for (name, text) in FILES {
            if let Some(file) = name.strip_prefix("Default/") {
                all.entry("Default").or_default().push((file.to_owned(), text.as_bytes().to_vec()));
            }
        }
        for (name, mut files) in all {
            files.sort();
            std::fs::write(
                packages.join(format!("{name}.sublime-package")),
                remex_config::zip::write(&files),
            )?;
        }
    }
    // Package Control wants to see which versions of Python there are.
    std::fs::write(folder.join("plugin_host-3.8"), "")?;
    #[cfg(unix)]
    {
        let tools = root.join("SharedSupport/bin");
        std::fs::create_dir_all(&tools)?;
        std::os::unix::fs::symlink(&real, tools.join("subl"))?;
        std::os::unix::fs::symlink(&real, &link)?;
    }
    Ok(link)
}

/// Adds the support to the editor. Plugins start after the first window.
pub fn install(app: &mut App) -> Rc<Host> {
    let host = Rc::new_cyclic(|me| Host {
        process: RefCell::new(None),
        python: RefCell::new(None),
        commands: RefCell::default(),
        events: RefCell::default(),
        loaded: RefCell::default(),
        done: RefCell::default(),
        next: Cell::new(0),
        dialogs: Cell::new(0),
        me: me.clone(),
    });
    HOST.set(Rc::downgrade(&host));
    app.plugins.hosts.push(host.clone());
    let h = host.clone();
    app.after(Duration::from_millis(50), move |app| h.start(app));
    host
}

impl Host {
    pub fn start(&self, app: &mut App) {
        let names = packages(app);
        if names.is_empty() || self.process.borrow().is_some() {
            return;
        }
        let count = match names.len() {
            1 => "1 legacy plugin".to_owned(),
            n => format!("{n} legacy plugins"),
        };
        let own = self.python.borrow().clone();
        let Some(python) = own.or_else(|| python(app)) else {
            app.log(format!(
                "{} need Python, which is optional. Run “Legacy Plugins: Install Support” from the command \
                 palette to use them.",
                names.join(", ")
            ));
            app.plugins.status = Some(format!("{count} off"));
            app.redraw = true;
            return;
        };
        if let Err(e) = self.launch(app, &python) {
            return app.log(format!("legacy plugins cannot start: {e}"));
        }
        app.plugins.status = Some(count);
        app.redraw = true;
        self.note(&["load".into(), strings(modules(app))]);
    }

    fn launch(&self, app: &App, python: &Path) -> std::io::Result<()> {
        let folder = install::folder(app).join("host");
        for part in ["Default", "fallback/package_control", "libraries"] {
            std::fs::create_dir_all(folder.join(part))?;
        }
        for (name, text) in FILES {
            let path = folder.join(name);
            if std::fs::read_to_string(&path).ok().as_deref() != Some(*text) {
                std::fs::write(path, text)?;
            }
        }
        let paths = &app.prefs.paths;
        // Package Control puts libraries there.
        std::fs::create_dir_all(paths.root.join("Lib/python38"))?;
        let mut command = Command::new(python);
        command
            .arg("-u")
            .arg(folder.join("remex_host.py"))
            .args([paths.packages(), paths.installed(), paths.root.join("Lib")])
            // Plugins see neither the user's own modules nor write next to
            // the files of packages.
            .env_remove("PYTHONPATH")
            .env_remove("PYTHONHOME")
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONUTF8", "1")
            .env("PYTHONPYCACHEPREFIX", folder.join("cache"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        let (input, output) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
        let (tx, messages) = channel();
        let waiting = Arc::new(AtomicBool::new(false));
        let (busy, handle) = (waiting.clone(), app.handle());
        std::thread::spawn(move || {
            read(BufReader::new(output), &tx, || {
                if !busy.load(Ordering::SeqCst) {
                    handle.post(|app| with_host(|h| h.pump(app)));
                }
            });
            drop(tx);
            handle.post(|app| with_host(|h| h.ended(app)));
        });
        *self.process.borrow_mut() = Some(Process { child, input, messages, waiting });
        Ok(())
    }

    /// Python has stopped by itself.
    fn ended(&self, app: &mut App) {
        if self.process.borrow().is_some() {
            self.stop();
            app.plugins.status = Some("legacy plugins stopped".into());
            app.log("the process of legacy plugins ended. Run “Legacy Plugins: Restart” to start it again.");
        }
    }

    pub fn stop(&self) {
        self.commands.borrow_mut().clear();
        self.events.borrow_mut().clear();
        self.loaded.borrow_mut().clear();
        self.done.borrow_mut().clear();
        self.dialogs.set(0);
        if let Some(mut p) = self.process.take() {
            // Without its input it ends. It gets a moment to do so.
            drop(p.input);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                let _ = p.child.kill();
                let _ = p.child.wait();
            });
        }
    }

    /// Uses another Python than the one that is installed.
    pub fn use_python(&self, python: PathBuf) {
        *self.python.borrow_mut() = Some(python);
    }

    pub fn is_running(&self) -> bool {
        self.process.borrow().is_some()
    }

    /// Modules that were loaded so far.
    pub fn loaded(&self) -> Vec<String> {
        self.loaded.borrow().clone()
    }

    pub fn commands(&self) -> Vec<String> {
        self.commands.borrow().keys().cloned().collect()
    }

    fn send(&self, message: Vec<Value>) -> bool {
        let mut line = json::to_string(&Value::Array(message));
        line.push('\n');
        let mut p = self.process.borrow_mut();
        p.as_mut().is_some_and(|p| p.input.write_all(line.as_bytes()).is_ok())
    }

    /// Tells something without waiting for an answer.
    fn note(&self, what: &[Value]) {
        self.send(std::iter::once("n".into()).chain(what.iter().cloned()).collect());
    }

    /// Asks for something and does what the plugin wants until it is done.
    fn request(&self, app: &mut App, what: &[Value]) -> Option<Value> {
        if self.dialogs.get() > 0 {
            // The plugin is busy with a dialog, and will do this afterwards.
            self.note(what);
            return None;
        }
        let me = self.next.get() + 1;
        self.next.set(me);
        if !self.send(["q".into(), me.into()].into_iter().chain(what.iter().cloned()).collect()) {
            return None;
        }
        let flag = self.process.borrow().as_ref()?.waiting.clone();
        let outer = flag.swap(true, Ordering::SeqCst);
        let begin = Instant::now();
        let result = loop {
            if let Some(v) = self.done.borrow_mut().remove(&me) {
                break Some(v);
            }
            if self.dialogs.get() > 0 {
                break None;
            }
            let next = match &*self.process.borrow() {
                Some(p) => p.messages.recv_timeout(Duration::from_millis(500)),
                None => break None,
            };
            match next {
                Ok(m) => self.handle(app, m),
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) if begin.elapsed() > PATIENCE => {
                    let name = what.get(1).and_then(Value::as_str).unwrap_or("");
                    app.log(format!(
                        "a legacy plugin takes too long ({name}), so the editor goes on without it"
                    ));
                    break None;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        flag.store(outer, Ordering::SeqCst);
        if !outer {
            self.pump(app);
        }
        result
    }

    /// Does what plugins asked for on their own.
    fn pump(&self, app: &mut App) {
        loop {
            let next = self.process.borrow().as_ref().and_then(|p| p.messages.try_recv().ok());
            let Some(m) = next else { break };
            self.handle(app, m);
        }
    }

    fn handle(&self, app: &mut App, m: Value) {
        let Value::Array(m) = m else { return };
        let id = m.get(1).and_then(Value::as_i64).unwrap_or(0);
        match m.first().and_then(Value::as_str) {
            Some("c") => {
                let name = m.get(2).and_then(Value::as_str).unwrap_or("");
                let args = m.get(3).map_or(&[][..], Value::items);
                if name == "app.ask" {
                    return self.ask(app, id, args);
                }
                if name == "app.executable_path" {
                    let path = program(app).unwrap_or_default();
                    self.send(vec!["r".into(), id.into(), path.display().to_string().into()]);
                    return;
                }
                let back: Rc<dyn Callbacks> = self.me.upgrade().expect("it runs");
                let reply = match api::call(app, &back, name, args) {
                    Ok(v) => vec!["r".into(), id.into(), v],
                    Err(e) => vec!["e".into(), id.into(), e.into()],
                };
                self.send(reply);
            }
            Some("d") => {
                self.done.borrow_mut().insert(id, m.get(2).cloned().unwrap_or_default());
            }
            Some("x") => self.told(app, &m[1..]),
            _ => {}
        }
    }

    /// A plugin waits for the answer, but the editor does not.
    fn ask(&self, app: &mut App, id: i64, args: &[Value]) {
        let text = args.first().and_then(Value::to_text).unwrap_or_default();
        let buttons = args.get(1).map_or(&[][..], Value::items).iter().filter_map(Value::to_text).collect();
        self.dialogs.set(self.dialogs.get() + 1);
        let me = self.me.clone();
        app.effects.push(Effect::Ask(
            text,
            buttons,
            Box::new(move |_, i| {
                if let Some(h) = me.upgrade() {
                    h.dialogs.set(h.dialogs.get().saturating_sub(1));
                    h.send(vec!["r".into(), id.into(), i.into()]);
                }
            }),
        ));
        app.redraw = true;
    }

    fn told(&self, app: &mut App, m: &[Value]) {
        let nothing = Value::Null;
        let get = |i: usize| m.get(i).unwrap_or(&nothing);
        match get(0).as_str() {
            Some("log") => app.log(get(1).as_str().unwrap_or("")),
            Some("plugins") => {
                let commands = get(1).as_object().cloned().unwrap_or_default();
                let plugin = |v: &Value| Plugin {
                    kind: v.items().first().and_then(Value::as_str).unwrap_or("app").to_owned(),
                    asks: v.items().get(1).is_some_and(Value::truthy),
                };
                *self.commands.borrow_mut() =
                    commands.iter().map(|(k, v)| (k.to_owned(), plugin(v))).collect();
                *self.events.borrow_mut() = get(2).items().iter().filter_map(Value::to_text).collect();
                *self.loaded.borrow_mut() = get(3).items().iter().filter_map(Value::to_text).collect();
                app.plugins.wants_changes = self.events.borrow().contains("on_text_changed");
            }
            Some("completions") => {
                let request = get(1).as_i64().unwrap_or(0) as u64;
                let items: Vec<_> = get(2).items().iter().filter_map(complete::from_value).collect();
                let wishes = complete::Wishes::from_flags(get(3).as_i64().unwrap_or(0));
                complete::add(app, request, items, wishes);
            }
            _ => {}
        }
    }

    fn listens(&self, event: &str) -> bool {
        let events = self.events.borrow();
        events.contains(event) || events.contains(&format!("{event}_async"))
    }

    fn restart(&self, app: &mut App) {
        self.stop();
        app.plugins.status = None;
        self.start(app);
    }
}

fn read(output: impl BufRead, to: &Sender<Value>, wake: impl Fn()) {
    for line in output.split(b'\n') {
        let Ok(line) = line else { break };
        let Ok(message) = json::parse(&String::from_utf8_lossy(&line)) else { continue };
        if to.send(message).is_err() {
            break;
        }
        wake();
    }
}

fn with_host(f: impl FnOnce(&Host)) {
    if let Some(h) = HOST.with_borrow(Weak::upgrade) {
        f(&h);
    }
}

fn strings(list: impl IntoIterator<Item = String>) -> Value {
    Value::Array(list.into_iter().map(Value::Str).collect())
}

fn view_id(v: Option<ViewId>) -> Value {
    v.map(|v| v.0 as i64).into()
}

fn window_id(w: Option<WindowId>) -> Value {
    w.map(|w| w.0 as i64).into()
}

impl Callbacks for Host {
    fn call(&self, app: &mut App, id: i64, args: Vec<Value>) {
        self.request(app, &["callback".into(), id.into(), args.into()]);
    }
}

impl PluginHost for Host {
    fn run_text(&self, app: &mut App, view: ViewId, name: &str, args: &Value) -> bool {
        if self.commands.borrow().get(name).is_none_or(|c| c.kind != "text") {
            return false;
        }
        self.request(app, &["run".into(), name.into(), Value::Null, view_id(Some(view)), args.clone()]);
        true
    }

    fn run_window(&self, app: &mut App, window: Option<WindowId>, name: &str, args: &Value) -> bool {
        match name {
            "install_legacy_plugins" => {
                install::ask(app);
                return true;
            }
            "remove_legacy_plugins" => {
                self.stop();
                install::remove(app);
                return true;
            }
            "restart_legacy_plugins" => {
                self.restart(app);
                return true;
            }
            "list_legacy_plugins" => {
                install::list(app, self);
                return true;
            }
            _ => {}
        }
        if self.commands.borrow().get(name).is_none_or(|c| c.kind == "text") {
            return false;
        }
        let window = window_id(window.or(app.active_window));
        self.request(app, &["run".into(), name.into(), window, Value::Null, args.clone()]);
        true
    }

    fn event(&self, app: &mut App, event: &Event) {
        if let Event::PackagesChanged = event {
            return self.restart(app);
        }
        if !self.is_running() {
            return;
        }
        let view = view_id(event.view());
        match event {
            Event::SettingsChanged(_) => return self.note(&["settings_changed".into(), view]),
            Event::Modified(v) if app.plugins.wants_changes => {
                let changes = app.buffer_mut(*v).take_changes();
                let buffer = app.buffer(*v).id.0 as i64;
                if !changes.is_empty() && changes.len() <= MAX_CHANGES {
                    self.note(&["text_changed".into(), buffer.into(), changes.into()]);
                }
            }
            Event::PostCommand(_, name, args) => {
                let (event, target) = match self.is_text_command(name) {
                    true => ("on_post_text_command", view),
                    false => ("on_post_window_command", window_id(app.active_window)),
                };
                if self.listens(event) {
                    self.note(&["event".into(), event.into(), target, name.as_str().into(), args.clone()]);
                }
                return;
            }
            Event::Hover(v, at, zone) => {
                if self.listens("on_hover") {
                    let at = app.buffer(*v).rope.byte_to_char(*at);
                    self.note(&["hover".into(), view, at.into(), Value::Int((*zone).into())]);
                }
                return;
            }
            _ => {}
        }
        let name = event.name();
        let target = match event {
            Event::NewWindow(w) | Event::PreCloseWindow(w) => window_id(Some(*w)),
            _ => view,
        };
        // These also attach and detach listeners.
        let always = match event {
            Event::Close(_) | Event::Exit => true,
            Event::New(_) | Event::Load(_) => app.plugins.wants_changes,
            _ => false,
        };
        if !self.listens(name) && !always {
            return;
        }
        let message = ["event".into(), name.into(), target];
        // Only what has to happen before something else is waited for.
        if matches!(event, Event::PreSave(_) | Event::PreClose(_) | Event::PreCloseWindow(_) | Event::Exit) {
            self.request(app, &message);
        } else {
            self.note(&message);
        }
    }

    fn query_context(&self, app: &mut App, view: ViewId, c: &Condition) -> Option<bool> {
        if !self.listens("on_query_context") {
            return None;
        }
        let op = match c.op {
            Op::Equal => 0i64,
            Op::NotEqual => 1,
            Op::RegexMatch => 2,
            Op::NotRegexMatch => 3,
            Op::RegexContains => 4,
            Op::NotRegexContains => 5,
        };
        let key = c.key.as_str().into();
        let what =
            ["context".into(), view_id(Some(view)), key, op.into(), c.operand.clone(), c.match_all.into()];
        self.request(app, &what)?.as_bool()
    }

    fn rewrite(&self, app: &mut App, view: ViewId, name: &str, args: &Value) -> Option<(String, Value)> {
        let text = self.is_text_command(name);
        let (event, kind, target) = match text {
            true => ("on_text_command", "text", view_id(Some(view))),
            false => ("on_window_command", "window", window_id(app.active_window)),
        };
        if !self.listens(event) {
            return None;
        }
        let new = self.request(app, &["rewrite".into(), kind.into(), target, name.into(), args.clone()])?;
        let new = new.items();
        Some((new.first()?.as_str()?.to_owned(), new.get(1).cloned().unwrap_or_default()))
    }

    fn completions(&self, app: &mut App, view: ViewId, prefix: &str, at: &[usize], request: u64) {
        if self.listens("on_query_completions") {
            let rope = app.rope(view);
            let at: Vec<Value> = at.iter().map(|b| rope.byte_to_char(*b).into()).collect();
            let view = view_id(Some(view));
            self.note(&["completions".into(), view, prefix.into(), at.into(), (request as i64).into()]);
        }
    }

    fn is_enabled(&self, app: &mut App, view: Option<ViewId>, name: &str, args: &Value) -> Option<bool> {
        if !self.commands.borrow().get(name)?.asks {
            return Some(true);
        }
        let window = window_id(app.active_window);
        let answer =
            self.request(app, &["is_enabled".into(), name.into(), window, view_id(view), args.clone()]);
        Some(answer.is_none_or(|a| a.truthy()))
    }

    fn label(&self, name: &str) -> Option<&'static str> {
        self.commands.borrow().contains_key(name).then_some("legacy")
    }

    fn file_changed(&self, app: &mut App, path: &str) {
        if !path.ends_with(".py") {
            return;
        }
        if !self.is_running() {
            return self.start(app);
        }
        if let Some(m) = module(path).filter(|_| app.prefs.packages.contains(path)) {
            self.note(&["load".into(), strings([m])]);
        }
    }
}

impl Host {
    /// Text commands of plugins are known, and others by their names.
    fn is_text_command(&self, name: &str) -> bool {
        match self.commands.borrow().get(name) {
            Some(c) => c.kind == "text",
            None => remex_editor::cmd_window::NAMES.binary_search(&name).is_err(),
        }
    }
}
