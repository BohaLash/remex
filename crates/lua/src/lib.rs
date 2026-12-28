//! Runs plugins written in Lua: the files `Packages/*/*.lua`.
//!
//! Lua starts only when there is a plugin or something is typed into the
//! console, so it costs nothing otherwise.

use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue, Variadic};
use remex_config::{Map, Value};
use remex_editor::api::{self, Callbacks};
use remex_editor::keymap::{Condition, Op};
use remex_editor::plugin::{Event, PluginHost};
use remex_editor::{App, ViewId, WindowId, complete, environment};
use std::cell::{Cell, OnceCell, RefCell};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// A plugin that blocks the editor longer than this is stopped.
const PATIENCE: Duration = Duration::from_secs(10);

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
    /// When the editor began to wait.
    since: Cell<Option<Instant>>,
    me: Weak<Host>,
}

/// Sets up Lua, and loads the plugins once the first window is on the screen.
pub fn install(app: &mut App) {
    let host = Rc::new_cyclic(|me| Host {
        lua: OnceCell::new(),
        own: OnceCell::new(),
        app: Cell::new(None),
        since: Cell::new(None),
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
        let begin = self.since.get();
        self.since.set(begin.or_else(|| Some(Instant::now())));
        let out = f();
        self.since.set(begin);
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
        let spawn = lua.create_function(move |_, (command, options, id): (LuaValue, LuaValue, i64)| {
            // As it is, while text for the editor has to be valid.
            let input = options.as_table().and_then(|t| t.get::<Option<mlua::LuaString>>("input").ok()?);
            let input = input.map_or(vec![], |s| s.as_bytes().to_vec());
            let (command, options) = (from_lua(&command, 0)?, from_lua(&options, 0)?);
            host(&me)?.with(|app| spawn(app, &command, &options, input, id))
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
        own.set("find_module", find)?;
        own.set("spawn", spawn)?;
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
        let me = self.me.clone();
        let triggers = mlua::HookTriggers::new().every_nth_instruction(1_000_000);
        lua.set_global_hook(triggers, move |_, _| {
            let since = me.upgrade().and_then(|h| h.since.get());
            if since.is_some_and(|s| s.elapsed() > PATIENCE) {
                return Err(mlua::Error::runtime("stopped, because it blocked the editor for too long"));
            }
            Ok(mlua::VmState::Continue)
        })?;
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
        match self.enter(app, || f.call::<R>(args)) {
            Ok(r) => Some(r),
            Err(e) => {
                app.log(e.to_string());
                None
            }
        }
    }

    fn args(&self, args: &Value) -> LuaValue {
        self.lua.get().and_then(|l| to_lua(l, args).ok()).unwrap_or(LuaValue::Nil)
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
            _ => (LuaValue::Nil, LuaValue::Nil),
        };
        self.run::<()>(app, "event", (name, target, a, b));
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
        let found: Option<(LuaValue, bool)> = self.run(app, "completions", (view.0, prefix, points));
        let Some((items, exclusive)) = found else { return };
        let items: Vec<_> =
            from_lua(&items, 0).unwrap_or_default().items().iter().filter_map(complete::from_value).collect();
        let wishes = complete::Wishes { no_words: exclusive, no_files: exclusive, ..Default::default() };
        complete::add(app, request, items, wishes);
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

/// Runs a program on another thread and gives its result to a callback.
fn spawn(app: &mut App, command: &Value, options: &Value, input: Vec<u8>, id: i64) {
    let words: Vec<String> = match command {
        Value::Array(a) => a.iter().filter_map(Value::to_text).collect(),
        c => vec!["/bin/sh".into(), "-c".into(), c.to_text().unwrap_or_default()],
    };
    let handle = app.handle();
    let mut c = Command::new(words.first().map_or("", |w| w));
    c.args(words.iter().skip(1)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = options.str("cwd") {
        c.current_dir(dir);
    }
    environment::load(app);
    environment::give(&mut c);
    for (k, v) in options.get("env").and_then(Value::as_object).iter().flat_map(|m| m.iter()) {
        match v {
            Value::Bool(false) => c.env_remove(k),
            v => c.env(k, v.to_text().unwrap_or_default()),
        };
    }
    std::thread::spawn(move || {
        let (code, out, err) = match c.spawn() {
            Ok(mut child) => {
                let (stdin, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
                // All pipes at once, as a full one would block the program.
                let (out, err) = std::thread::scope(|s| {
                    s.spawn(move || stdin.map(|mut p| p.write_all(&input)));
                    let err = s.spawn(move || read(err));
                    (read(out), err.join().unwrap_or_default())
                });
                (child.wait().ok().and_then(|s| s.code()).unwrap_or(-1), out, err)
            }
            Err(e) => (-1, vec![], e.to_string().into_bytes()),
        };
        handle.post(move |app| {
            let Some(host) = HOST.with_borrow(Weak::upgrade) else { return };
            let result = host.lua.get().and_then(|lua| {
                let t = lua.create_table().ok()?;
                t.set("code", code).ok()?;
                t.set("stdout", lua.create_string(out).ok()?).ok()?;
                t.set("stderr", lua.create_string(err).ok()?).ok()?;
                Some(t)
            });
            host.run::<()>(app, "callback", (id, result));
        });
    });
}

fn read(pipe: Option<impl Read>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(mut p) = pipe {
        let _ = p.read_to_end(&mut out);
    }
    out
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
