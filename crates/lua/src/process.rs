//! Programs that plugins run: to their end, or as long as the plugin wants.

use crate::HOST;
use remex_config::{Map, Value};
use remex_editor::api::Callbacks;
use remex_editor::app::Handle;
use remex_editor::{App, environment};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::process::{Command, Stdio};
use std::rc::Weak;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Input that a program did not read yet. More than this is refused.
const WAITING: usize = 64 << 20;
/// How long a program has to end by itself when it is stopped.
const GRACE: Duration = Duration::from_secs(1);

/// A program with its options, ready to start on another thread: it may have
/// to wait for the variables of the shell.
fn command(app: &App, command: &Value, options: &Value) -> impl FnOnce() -> Command + Send + use<> {
    let words: Vec<String> = match command {
        Value::Array(a) => a.iter().filter_map(Value::to_text).collect(),
        c => vec!["/bin/sh".into(), "-c".into(), c.to_text().unwrap_or_default()],
    };
    let dir = options.str("cwd").map(str::to_owned);
    let env = options.get("env").and_then(Value::as_object).cloned().unwrap_or_default();
    environment::load(app);
    move || {
        let mut c = Command::new(words.first().map_or("", |w| w));
        c.args(words.iter().skip(1)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(dir) = dir {
            c.current_dir(dir);
        }
        environment::give(&mut c);
        c.envs(env.iter().map(|(k, v)| (k, v.to_text().unwrap_or_default())));
        c
    }
}

/// Runs a program on another thread and gives its result to a callback.
pub fn spawn(app: &mut App, what: &Value, options: &Value, id: i64) {
    let c = command(app, what, options);
    let mut result = Map::new();
    let handle = app.handle();
    let input = options.str("input").unwrap_or("").to_owned();
    std::thread::spawn(move || {
        match c().spawn() {
            Ok(mut child) => {
                let (stdin, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
                // All pipes at once, as a full one would block the program.
                let (out, err) = std::thread::scope(|s| {
                    s.spawn(move || stdin.map(|mut p| p.write_all(input.as_bytes())));
                    let err = s.spawn(move || read(err));
                    (read(out), err.join().unwrap_or_default())
                });
                result.insert("stdout", out);
                result.insert("stderr", err);
                let code = child.wait().ok().and_then(|s| s.code());
                result.insert("code", code.map_or(-1, i64::from));
            }
            Err(e) => {
                result.insert("code", -1i64);
                result.insert("stdout", "");
                result.insert("stderr", e.to_string());
            }
        }
        answer(&handle, id, result.into());
    });
}

/// Looks for a program and gives its path to a callback, or nothing.
pub fn find(app: &App, name: &Value, outside: &Value, id: i64) {
    environment::load(app);
    let name = name.to_text().unwrap_or_default();
    let outside: Vec<_> = outside.items().iter().filter_map(Value::as_str).map(Into::into).collect();
    let handle = app.handle();
    std::thread::spawn(move || {
        let path = environment::find_program(&name, &outside).map(|p| p.to_string_lossy().into_owned());
        answer(&handle, id, path.into());
    });
}

fn answer(handle: &Handle, id: i64, value: Value) {
    handle.post(move |app| {
        if let Some(host) = HOST.with_borrow(Weak::upgrade) {
            Callbacks::call(&*host, app, id, vec![value]);
        }
    });
}

fn read(pipe: Option<impl Read>) -> String {
    let mut out = Vec::new();
    if let Some(mut p) = pipe {
        let _ = p.read_to_end(&mut out);
    }
    String::from_utf8_lossy(&out).into_owned()
}

const STARTING: i32 = -1;

/// What the threads of a program and the plugin share.
#[derive(Default)]
struct State {
    /// The process group: 0 before it starts and after its end, or `STARTING`.
    group: i32,
    stopped: bool,
    /// What the program did not read yet, and how much of it is being written.
    input: Vec<u8>,
    writing: usize,
    /// No more input comes.
    closed: bool,
    /// How many pipes are read, and which of them wait for the plugin.
    open: usize,
    unseen: [bool; 2],
}

impl State {
    fn signal(&self, signal: i32) {
        if self.group > 0 {
            // SAFETY: only signals the group of a child that was not waited
            // for yet, so nothing else can have its number.
            unsafe { libc::kill(-self.group, signal) };
        }
    }
}

/// The state, and a bell for each change of it.
#[derive(Default)]
struct Shared(Mutex<State>, Condvar);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.lock());
        self.1.notify_all();
    }

    fn until(&self, done: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        let mut state = self.lock();
        while !done(&state) {
            state = self.1.wait(state).unwrap();
        }
        state
    }
}

/// A program that runs until it ends or this is dropped.
pub struct Process(Arc<Shared>);

impl Process {
    pub fn start(app: &App, what: &Value, options: &Value, id: i64) -> Process {
        let c = command(app, what, options);
        let handle = app.handle();
        let shared = Arc::<Shared>::default();
        let process = Process(shared.clone());
        std::thread::spawn(move || {
            let mut c = c();
            // Together with programs that it starts.
            std::os::unix::process::CommandExt::process_group(&mut c, 0);
            {
                let mut state = shared.lock();
                if state.stopped {
                    return;
                }
                state.group = STARTING;
            }
            // Without the lock, as it takes a moment.
            let child = c.spawn();
            let mut state = shared.lock();
            state.group = child.as_ref().map_or(0, |c| c.id() as i32);
            state.open = 2;
            if state.stopped {
                state.signal(libc::SIGTERM);
            }
            drop(state);
            let mut child = match child {
                Ok(child) => child,
                Err(e) => return tell(&handle, &shared, id, EXIT, e.to_string().into_bytes(), None),
            };
            let file = |pipe: Option<OwnedFd>| File::from(pipe.expect("is a pipe"));
            let (stdin, to) = (file(child.stdin.take().map(Into::into)), shared.clone());
            std::thread::spawn(move || feed(stdin, &to));
            let pipes = [child.stdout.take().map(Into::into), child.stderr.take().map(Into::into)];
            for (kind, pipe) in pipes.into_iter().enumerate() {
                let (pipe, handle, shared) = (file(pipe), handle.clone(), shared.clone());
                std::thread::spawn(move || follow(pipe, &handle, &shared, id, kind));
            }
            // It keeps its number until the others of its group are gone.
            let pid = child.id();
            // SAFETY: waits for our own child; the struct is only written to.
            unsafe {
                let mut info = std::mem::zeroed();
                while libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT) == -1
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                }
            }
            let status = {
                let mut state = shared.lock();
                state.signal(libc::SIGKILL);
                state.group = 0;
                child.wait()
            };
            // What it wrote comes first, unless somebody else keeps the pipe.
            let (mut state, begin) = (shared.lock(), Instant::now());
            while state.open > 0 && !state.stopped && begin.elapsed() < GRACE {
                state = shared.1.wait_timeout(state, GRACE).unwrap().0;
            }
            drop(state);
            tell(&handle, &shared, id, EXIT, vec![], status.ok().and_then(|s| s.code()));
        });
        process
    }

    /// Tells whether the program is going to get it.
    pub fn write(&self, text: &[u8]) -> bool {
        let mut state = self.0.lock();
        let can = !state.closed && state.input.len() + state.writing + text.len() <= WAITING;
        if can {
            state.input.extend_from_slice(text);
            self.0.1.notify_all();
        }
        can
    }

    /// The program finds the end of its input after what was written. Tells
    /// whether that is news.
    pub fn close(&self) -> bool {
        let mut news = false;
        self.0.change(|s| news = !std::mem::replace(&mut s.closed, true));
        news
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.0.change(|state| {
            state.stopped = true;
            state.closed = true;
            state.signal(libc::SIGTERM);
        });
        if self.0.lock().group != 0 {
            let shared = self.0.clone();
            std::thread::spawn(move || {
                std::thread::sleep(GRACE);
                shared.lock().signal(libc::SIGKILL);
            });
        }
    }
}

/// Stops programs before the editor quits, which nothing survives.
pub fn stop_all(all: Vec<(i64, Process)>) {
    let all: Vec<_> = all.into_iter().map(|p| p.1.0.clone()).collect();
    let begin = Instant::now();
    while all.iter().any(|p| p.lock().group != 0) && begin.elapsed() < GRACE / 4 {
        std::thread::sleep(Duration::from_millis(5));
    }
    all.iter().for_each(|p| p.lock().signal(libc::SIGKILL));
}

/// Writes what the plugin gives. A program that reads no more gets nothing, and
/// the plugin hears of its end.
fn feed(mut stdin: File, shared: &Shared) {
    let mut good = true;
    loop {
        let mut state = shared.until(|s| s.closed || !s.input.is_empty());
        let text = std::mem::take(&mut state.input);
        state.writing = text.len();
        drop(state);
        if text.is_empty() {
            return;
        }
        good = good && stdin.write_all(&text).is_ok();
        shared.lock().writing = 0;
    }
}

/// Goes on only when the plugin has seen the last part, so that a program cannot
/// fill the memory.
fn follow(mut pipe: File, handle: &Handle, shared: &Arc<Shared>, id: i64, kind: usize) {
    let mut buffer = vec![0; 64 << 10];
    while let Ok(n @ 1..) = pipe.read(&mut buffer) {
        shared.lock().unseen[kind] = true;
        tell(handle, shared, id, kind, buffer[..n].to_vec(), None);
        if shared.until(|s| s.stopped || !s.unseen[kind]).stopped {
            break;
        }
    }
    shared.change(|s| s.open -= 1);
}

/// What there is to tell of a program.
const KINDS: [&str; 3] = ["output", "error", "exit"];
const EXIT: usize = 2;

/// Gives news of a program to its plugin.
fn tell(handle: &Handle, shared: &Arc<Shared>, id: i64, kind: usize, bytes: Vec<u8>, code: Option<i32>) {
    let shared = shared.clone();
    handle.post(move |app| {
        if let Some(host) = HOST.with_borrow(Weak::upgrade) {
            host.process_event(app, id, KINDS[kind], &bytes, code);
        }
        if kind != EXIT {
            shared.change(|s| s.unseen[kind] = false);
        }
    });
}
