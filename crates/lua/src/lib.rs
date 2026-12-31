//! Runs plugins written in Lua: the files `Packages/*/*.lua`.
//!
//! Lua starts only when there is a plugin or something is typed into the
//! console, so it costs nothing otherwise.

mod process;
mod watch;

use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue, Variadic};
use process::Process;
use remex_config::{Map, Value, map};
use remex_editor::api::{self, Callbacks};
use remex_editor::keymap::{Condition, Op};
use remex_editor::plugin::{Event, PluginHost};
use remex_editor::{App, ViewId, WindowId};
use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use watch::Watch;

/// Garbage is collected once no plugin did anything for this time, if there may
/// be as many bytes of it. It takes about so long at once. Only the first step can
/// take longer, some 0.7 ms for each MB, as Lua drops the newest garbage as a whole.
const IDLE: Duration = Duration::from_secs(2);
const GARBAGE: usize = 1 << 20;
const SLICE: Duration = Duration::from_millis(4);

/// The name of the metatable that lists have, as an empty one looks like any
/// other table.
const LIST: &str = "remex.list";

/// Settings with the key of this name switch plugins off.
const IGNORED: &str = "ignored_packages";

thread_local! {
    static HOST: RefCell<Weak<Host>> = const { RefCell::new(Weak::new()) };
}

pub struct Host {
    lua: OnceCell<Lua>,
    own: OnceCell<Table>,
    /// The editor, while one of its functions is waiting for Lua.
    app: Cell<Option<NonNull<App>>>,
    watch: Watch,
    /// When a plugin did something last, and the memory of Lua after garbage was
    /// collected.
    acted: Cell<Instant>,
    kept: Cell<usize>,
    /// Garbage is about to be collected.
    tidies: Cell<bool>,
    /// Running programs by the number of their callback.
    processes: RefCell<Vec<(i64, Process)>>,
    /// The changes that a plugin hears of right now.
    piped: Cell<Option<(process::Source, process::Edits)>>,
    me: Weak<Host>,
}

/// Sets up Lua, and loads the plugins once the first window is on the screen.
pub fn install(app: &mut App) {
    let host = Rc::new_cyclic(|me| Host {
        lua: OnceCell::new(),
        own: OnceCell::new(),
        app: Cell::new(None),
        watch: Watch::default(),
        acted: Cell::new(Instant::now()),
        kept: Cell::new(0),
        tidies: Cell::new(false),
        processes: RefCell::default(),
        piped: Cell::default(),
        me: me.clone(),
    });
    HOST.set(Rc::downgrade(&host));
    app.plugins.hosts.push(host.clone());
    app.after(Duration::ZERO, move |app| host.load_all(app));
}

fn is_plugin(path: &str) -> bool {
    path.ends_with(".lua") && path.matches('/').count() == 2
}

impl Host {
    fn load_all(&self, app: &mut App) {
        let ignored = app.prefs.global().strings(IGNORED);
        for path in app.prefs.packages.with_extension("lua").into_iter().filter(|p| is_plugin(p)) {
            if !ignored.iter().any(|i| path.split('/').nth(1) == Some(i)) {
                self.load(app, &path);
            }
        }
    }

    fn load(&self, app: &mut App, path: &str) {
        let code = app.prefs.packages.read(path);
        let code = code.map(|c| self.lua(app).create_string(c).map_err(|e| e.to_string()));
        match code.transpose() {
            Ok(code) => drop(self.run::<()>(app, "load", (path, code))),
            Err(e) => app.log(format!("{path}: {e}")),
        }
    }

    /// Makes the editor available to Lua while `f` runs.
    fn enter<R>(&self, app: &mut App, f: impl FnOnce() -> R) -> R {
        let outer = self.app.replace(Some(NonNull::from(app)));
        let first = self.watch.begin();
        let out = f();
        if first {
            self.watch.end();
        }
        self.app.set(outer);
        out
    }

    /// The editor, for a function that Lua calls.
    fn with<R>(&self, f: impl FnOnce(&mut App) -> R) -> mlua::Result<R> {
        let Some(mut app) = self.app.take() else {
            return Err(mlua::Error::runtime("the editor is not available now"));
        };
        // SAFETY: `enter` put the pointer there from a unique reference that
        // is not used before it returns. Taking the pointer out makes sure
        // that there is only one reference at a time.
        let out = f(unsafe { app.as_mut() });
        self.app.set(Some(app));
        Ok(out)
    }

    fn lua(&self, app: &mut App) -> &Lua {
        if self.lua.get().is_none() {
            let lua = Lua::new();
            let own = self.start(&lua);
            let _ = self.lua.set(lua);
            match own {
                Ok(own) => drop(self.own.set(own)),
                Err(e) => app.log(format!("Lua did not start: {e}")),
            }
        }
        self.lua.get().expect("set above")
    }

    fn start(&self, lua: &Lua) -> mlua::Result<Table> {
        let host = |me: &Weak<Host>| me.upgrade().ok_or_else(|| mlua::Error::runtime("the editor has quit"));
        let own = lua.create_table()?;
        let me = self.me.clone();
        let call = lua.create_function(move |lua, (name, args): (String, Variadic<LuaValue>)| {
            let host = host(&me)?;
            let mut values = Vec::with_capacity(args.len());
            for a in args.iter() {
                values.push(from_lua(a, 0)?);
            }
            let back: Rc<dyn Callbacks> = host.clone();
            let result = host.with(|app| api::call(app, &back, &name, &values))?;
            to_lua(lua, &result.map_err(mlua::Error::runtime)?)
        })?;
        let me = self.me.clone();
        let find = lua.create_function(move |_, name: String| {
            let host = host(&me)?;
            let file = name.replace('.', "/");
            host.with(|app| {
                let paths = [format!("Packages/{file}.lua"), format!("Packages/{file}/init.lua")];
                paths.into_iter().find(|p| app.prefs.packages.read(p).is_some())
            })
        })?;
        let me = self.me.clone();
        let encoded = lua.create_function(move |lua, view: u64| {
            let bytes = host(&me)?.with(|app| {
                let b = app.buffer(app.views.get(&ViewId(view))?.id);
                remex_text::save::encode(&b.rope, b.encoding, b.line_ending)
            })?;
            bytes.map(|b| lua.create_string(b)).transpose()
        })?;
        own.set("encoded", encoded)?;
        for name in ["spawn", "start", "pipe", "apply", "find_program", "write", "stop"] {
            let me = self.me.clone();
            let f = move |_: &Lua, (a, b, id): (LuaValue, LuaValue, i64)| host(&me)?.program(name, a, b, id);
            own.set(name, lua.create_function(f)?)?;
        }
        let list = lua.create_table()?;
        lua.set_named_registry_value(LIST, &list)?;
        own.set("list", list)?;
        own.set("null", LuaValue::NULL)?;
        own.set("find_module", find)?;
        own.set(
            "traceback",
            lua.create_function(|lua, e: LuaValue| {
                let text = match &e {
                    LuaValue::Error(e) => e.to_string(),
                    e => e.to_string()?,
                };
                lua.traceback(Some(&text), 1)
            })?,
        )?;
        self.watch.install(lua)?;
        lua.load(include_str!("runtime.lua")).set_name("=remex").call::<()>((call, own.clone()))?;
        Ok(own)
    }

    /// Calls a function of the runtime.
    fn run<R: mlua::FromLuaMulti>(
        &self,
        app: &mut App,
        name: &str,
        args: impl mlua::IntoLuaMulti,
    ) -> Option<R> {
        self.lua(app);
        let f: Function = self.own.get()?.get(name).ok()?;
        let result = self.enter(app, || f.call::<R>(args));
        self.tidy_later(app);
        match result {
            Ok(r) => Some(r),
            Err(e) => {
                app.log(e.to_string());
                None
            }
        }
    }

    /// Lua only collects garbage while it needs memory. What a large job left
    /// would stay until a plugin does something again.
    fn tidy_later(&self, app: &mut App) {
        self.acted.set(Instant::now());
        let used = self.lua.get().map_or(0, Lua::used_memory);
        if used > self.kept.get() + GARBAGE && !self.tidies.replace(true) {
            self.tidy_after(app, IDLE, 2);
        }
    }

    fn tidy_after(&self, app: &mut App, wait: Duration, cycles: u8) {
        let me = self.me.clone();
        app.after(wait, move |app| me.upgrade().iter().for_each(|host| host.tidy(app, cycles)));
    }

    /// The first cycle may have begun before the last garbage was there, so there
    /// are two.
    fn tidy(&self, app: &mut App, mut cycles: u8) {
        let Some(lua) = self.lua.get() else { return };
        let left = IDLE.saturating_sub(self.acted.get().elapsed());
        if !left.is_zero() {
            return self.tidy_after(app, left, 2);
        }
        let begin = Instant::now();
        // What is collected may have a function for that.
        self.enter(app, || {
            while cycles > 0 && begin.elapsed() < SLICE {
                match lua.gc_step() {
                    Ok(is_end) => cycles -= u8::from(is_end),
                    Err(_) => cycles = 0,
                }
            }
        });
        if cycles > 0 {
            return self.tidy_after(app, Duration::from_millis(1), cycles);
        }
        self.kept.set(lua.used_memory());
        self.tidies.set(false);
        give_back();
    }

    fn args(&self, args: &Value) -> LuaValue {
        self.lua.get().and_then(|l| to_lua(l, args).ok()).unwrap_or(LuaValue::Nil)
    }

    /// What Lua does with programs. All in one function, as each that Lua can
    /// call takes room.
    fn program(&self, what: &str, a: LuaValue, b: LuaValue, id: i64) -> mlua::Result<bool> {
        let at = self.processes.borrow().iter().position(|p| p.0 == id);
        match (what, at) {
            ("write", None) | ("stop", None) => return Ok(false),
            ("apply", _) => {
                let Some((source, changes)) = self.piped.take() else { return Ok(false) };
                return self.with(|app| {
                    source.is_same(app) && remex_editor::cmd_diff::replace(app, source.view, &changes)
                });
            }
            ("stop", Some(at)) => {
                self.processes.borrow_mut().remove(at);
                return Ok(true);
            }
            // Without a text the input ends.
            ("write", Some(at)) => {
                let process = &self.processes.borrow()[at].1;
                return Ok(match a {
                    LuaValue::String(text) => process.write(&text.as_bytes()),
                    _ => process.close(),
                });
            }
            _ => {}
        }
        // As it is, while text for the editor has to be valid.
        let input = b.as_table().and_then(|t| t.get::<Option<mlua::LuaString>>("input").ok()?);
        let input = input.map_or(vec![], |s| s.as_bytes().to_vec());
        let (a, b) = (from_lua(&a, 0)?, from_lua(&b, 0)?);
        self.with(|app| match what {
            "spawn" => process::spawn(app, &a, &b, input, id),
            "start" => self.processes.borrow_mut().push((id, Process::start(app, &a, &b, id))),
            "pipe" => {
                let view = ViewId(b.get("view").and_then(Value::as_f64).unwrap_or(0.0) as u64);
                if app.views.contains_key(&view) {
                    let process = Process::pipe(app, view, &a, &b, id);
                    self.processes.borrow_mut().push((id, process));
                }
            }
            _ => process::find(app, &a, &b, id),
        })?;
        Ok(true)
    }

    /// A program ran to its end.
    fn spawned(&self, app: &mut App, id: i64, code: i32, out: &[u8], err: &[u8]) {
        let table = |lua: &Lua| {
            let t = lua.create_table()?;
            t.set("code", code)?;
            t.set("stdout", lua.create_string(out)?)?;
            t.set("stderr", lua.create_string(err)?)?;
            Ok::<_, mlua::Error>(t)
        };
        if let Ok(result) = table(self.lua(app)) {
            self.run::<()>(app, "callback", (id, result));
        }
    }

    fn has_process(&self, id: i64) -> bool {
        self.processes.borrow().iter().any(|p| p.0 == id)
    }

    /// A program is done with a text, or was stopped.
    fn piped(&self, app: &mut App, id: i64, source: process::Source, mut result: process::Piped) {
        let Some(at) = self.processes.borrow().iter().position(|p| p.0 == id) else { return };
        // This also ends it if it still runs.
        self.processes.borrow_mut().remove(at);
        if !source.is_same(app) {
            result.why = Some("changed");
        }
        let table = |lua: &Lua| {
            let t = lua.create_table()?;
            t.set("code", result.code)?;
            t.set("stderr", lua.create_string(&result.error)?)?;
            t.set("stopped", result.why)?;
            t.set("places", result.changes.len())?;
            Ok::<_, mlua::Error>(t)
        };
        if let Ok(t) = table(self.lua(app)) {
            self.piped.set(Some((source, result.changes)));
            self.run::<()>(app, "callback", (id, t));
            self.piped.set(None);
        }
    }

    /// A program wrote something or ended. Nothing is heard of one that was
    /// stopped.
    fn process_event(&self, app: &mut App, id: i64, kind: &str, bytes: &[u8], code: Option<i32>) {
        let Some(at) = self.processes.borrow().iter().position(|p| p.0 == id) else { return };
        if kind == "exit" {
            self.processes.borrow_mut().remove(at);
        }
        if let Ok(text) = self.lua(app).create_string(bytes) {
            self.run::<()>(app, "callback", (id, kind, text, code));
        }
    }

    fn command(
        &self,
        app: &mut App,
        kind: &str,
        name: &str,
        args: &Value,
        view: Option<ViewId>,
        window: Option<WindowId>,
    ) -> bool {
        if self.lua.get().is_none() || self.run::<bool>(app, "has_command", (name, kind)) != Some(true) {
            return false;
        }
        let args = self.args(args);
        self.run::<()>(app, "run", (name, view.map(|v| v.0), window.map(|w| w.0), args));
        true
    }
}

impl Callbacks for Host {
    fn call(&self, app: &mut App, id: i64, args: Vec<Value>) {
        let args: MultiValue = args.iter().map(|a| self.args(a)).collect();
        let mut all = args;
        all.push_front(LuaValue::Integer(id));
        self.run::<()>(app, "callback", all);
    }
}

impl PluginHost for Host {
    fn run_text(&self, app: &mut App, view: ViewId, name: &str, args: &Value) -> bool {
        self.command(app, "text", name, args, Some(view), None)
    }

    fn run_window(&self, app: &mut App, window: Option<WindowId>, name: &str, args: &Value) -> bool {
        if name == "eval" {
            let Some(code) = args.str("code") else { return false };
            self.run::<()>(app, "eval", code);
            return true;
        }
        self.command(app, "window", name, args, None, window.or(app.active_window))
    }

    fn event(&self, app: &mut App, event: &Event) {
        if matches!(event, Event::PackagesChanged) {
            if self.lua.get().is_some() {
                self.run::<()>(app, "forget_all", ());
            }
            return self.load_all(app);
        }
        if self.lua.get().is_none() {
            return;
        }
        let name = event.name().trim_start_matches("on_");
        let target = match event {
            Event::NewWindow(w) | Event::PreCloseWindow(w) => Some(w.0),
            e => e.view().map(|v| v.0),
        };
        let (a, b) = match event {
            Event::Hover(_, at, zone) => {
                let at = event.view().map_or(0, |v| app.buffer(v).rope.byte_to_char(*at));
                (LuaValue::Integer(at as i64), LuaValue::Integer((*zone).into()))
            }
            Event::PostCommand(_, command, args) => (self.args(&command.as_str().into()), self.args(args)),
            Event::FilesChanged(files) => {
                let file = |(path, what): &(std::path::PathBuf, &str)| {
                    map! { "path" => path.to_string_lossy().as_ref(), "kind" => *what }.into()
                };
                (self.args(&Value::Array(files.iter().map(file).collect())), LuaValue::Nil)
            }
            Event::PreRename(id, old, new) => {
                let paths = [old, new].map(|p| Value::from(p.to_string_lossy().as_ref()));
                (self.args(&Value::Array(paths.to_vec())), LuaValue::Integer(*id as i64))
            }
            Event::PreSave(v) => (LuaValue::Boolean(app.can_hold_save(*v)), LuaValue::Nil),
            Event::CompletionSelected(_, contents) => (self.args(&contents.as_str().into()), LuaValue::Nil),
            Event::Modified(_) => (self.args(&Value::Array((*app.plugins.changes).clone())), LuaValue::Nil),
            _ => (LuaValue::Nil, LuaValue::Nil),
        };
        self.run::<()>(app, "event", (name, target, a, b));
        if matches!(event, Event::Exit) {
            process::stop_all(self.processes.take());
        }
    }

    fn query_context(&self, app: &mut App, view: ViewId, c: &Condition) -> Option<bool> {
        self.lua.get()?;
        let op = match c.op {
            Op::Equal => "equal",
            Op::NotEqual => "not_equal",
            Op::RegexMatch => "regex_match",
            Op::NotRegexMatch => "not_regex_match",
            Op::RegexContains => "regex_contains",
            Op::NotRegexContains => "not_regex_contains",
        };
        let operand = self.args(&c.operand);
        self.run(app, "context", (view.0, c.key.as_str(), op, operand, c.match_all))?
    }

    fn rewrite(&self, app: &mut App, view: ViewId, name: &str, args: &Value) -> Option<(String, Value)> {
        self.lua.get()?;
        let args = self.args(args);
        let (name, args): (Option<String>, LuaValue) = self.run(app, "rewrite", (view.0, name, args))?;
        Some((name?, from_lua(&args, 0).ok()?))
    }

    fn completions(&self, app: &mut App, view: ViewId, prefix: &str, at: &[usize], request: u64) {
        if self.lua.get().is_none() {
            return;
        }
        let rope = app.rope(view);
        let points: Vec<usize> = at.iter().map(|b| rope.byte_to_char(*b)).collect();
        self.run::<()>(app, "completions", (view.0, prefix, points, request));
    }

    fn is_enabled(&self, app: &mut App, view: Option<ViewId>, name: &str, args: &Value) -> Option<bool> {
        self.lua.get()?;
        let (args, window) = (self.args(args), app.active_window.map(|w| w.0));
        self.run(app, "is_enabled", (name, view.map(|v| v.0), window, args))?
    }

    fn file_changed(&self, app: &mut App, path: &str) {
        if !path.ends_with(".lua") {
            return;
        }
        let Some(package) = path.split('/').nth(1).map(str::to_owned) else { return };
        if self.lua.get().is_some() {
            self.run::<()>(app, "forget_modules", package.as_str());
        }
        if is_plugin(path) {
            if !app.prefs.packages.contains(path) {
                self.run::<()>(app, "load", path);
                return;
            }
            return self.load(app, path);
        }
        // Another file is used by the plugins of its package.
        let start = format!("Packages/{package}/");
        for p in app.prefs.packages.with_extension("lua") {
            if is_plugin(&p) && p.starts_with(&start) {
                self.load(app, &p);
            }
        }
    }
}

/// The system does not get memory back by itself that is free again, but only
/// keeps it for later.
fn give_back() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: usize) -> usize;
        }
        // SAFETY: this may be called at any time. It is for all zones, and as
        // much as there is.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: this may be called at any time.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn to_lua(lua: &Lua, v: &Value) -> mlua::Result<LuaValue> {
    Ok(match v {
        Value::Null => LuaValue::Nil,
        Value::Bool(b) => LuaValue::Boolean(*b),
        Value::Int(i) => LuaValue::Integer(*i),
        Value::Float(f) => LuaValue::Number(*f),
        Value::Str(s) => LuaValue::String(lua.create_string(s)?),
        Value::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (i, x) in a.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, x)?)?;
            }
            if a.is_empty() {
                t.set_metatable(Some(lua.named_registry_value(LIST)?))?;
            }
            LuaValue::Table(t)
        }
        Value::Object(m) => {
            let t = lua.create_table_with_capacity(0, m.len())?;
            for (k, x) in m.iter() {
                t.raw_set(k, to_lua(lua, x)?)?;
            }
            LuaValue::Table(t)
        }
    })
}

fn from_lua(v: &LuaValue, depth: usize) -> mlua::Result<Value> {
    if depth > 64 {
        return Err(mlua::Error::runtime("a table is nested too deeply"));
    }
    Ok(match v {
        LuaValue::Nil => Value::Null,
        LuaValue::LightUserData(p) if p.0.is_null() => Value::Null,
        LuaValue::Boolean(b) => Value::Bool(*b),
        LuaValue::Integer(i) => Value::Int(*i),
        LuaValue::Number(f) => Value::Float(*f),
        LuaValue::String(s) => Value::Str(s.to_string_lossy()),
        LuaValue::Table(t) => {
            // A table with a first element is a list.
            let n = t.raw_len();
            if n > 0 {
                let items = (1..=n).map(|i| from_lua(&t.raw_get(i)?, depth + 1));
                return Ok(Value::Array(items.collect::<mlua::Result<_>>()?));
            }
            if t.metatable().is_some_and(|m| m.raw_get("is_list").unwrap_or(false)) {
                return Ok(Value::Array(vec![]));
            }
            let mut m = Map::new();
            for pair in t.pairs::<LuaValue, LuaValue>() {
                let (k, x) = pair?;
                m.insert(k.to_string()?, from_lua(&x, depth + 1)?);
            }
            Value::Object(m)
        }
        other => {
            let kind = other.type_name();
            return Err(mlua::Error::runtime(format!("the editor cannot use a {kind} here")));
        }
    })
}
