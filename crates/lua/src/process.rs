//! Programs that plugins run: to their end, or as long as the plugin wants.

use crate::HOST;
use remex_config::{Map, Value};
use remex_editor::api::Callbacks;
use remex_editor::app::Handle;
use remex_editor::{App, environment};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Weak;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel, sync_channel};
use std::sync::{Arc, Mutex};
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
pub fn find(app: &App, name: String, outside: Vec<PathBuf>, id: i64) {
    environment::load(app);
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

/// The process group of a program: 0 before it starts and after its end.
#[derive(Default)]
struct Group {
    id: i32,
    stopped: bool,
}

impl Group {
    fn signal(&self, signal: i32) {
        if self.id > 0 {
            // SAFETY: only signals the group of a child that was not waited
            // for yet, so nothing else can have its number.
            unsafe { libc::kill(-self.id, signal) };
        }
    }
}

/// A program that runs until it ends or this is dropped.
pub struct Process {
    input: Option<Sender<Vec<u8>>>,
    waiting: Arc<AtomicUsize>,
    group: Arc<Mutex<Group>>,
}

impl Process {
    pub fn start(app: &App, what: &Value, options: &Value, id: i64) -> Process {
        let c = command(app, what, options);
        let handle = app.handle();
        let (input, texts) = channel::<Vec<u8>>();
        let (waiting, group) = (Arc::new(AtomicUsize::new(0)), Arc::<Mutex<Group>>::default());
        let process = Process { input: Some(input), waiting: waiting.clone(), group: group.clone() };
        std::thread::spawn(move || {
            let mut c = c();
            // Together with programs that it starts.
            std::os::unix::process::CommandExt::process_group(&mut c, 0);
            let mut child = {
                let mut group = group.lock().unwrap();
                if group.stopped {
                    return;
                }
                match c.spawn() {
                    Ok(child) => {
                        group.id = child.id() as i32;
                        child
                    }
                    Err(e) => return tell(&handle, id, "exit", e.to_string().into_bytes(), None, || {}),
                }
            };
            let stdin = child.stdin.take();
            std::thread::spawn(move || {
                let mut stdin = stdin;
                for text in texts {
                    if stdin.as_mut().is_some_and(|p| p.write_all(&text).is_err()) {
                        stdin = None;
                    }
                    waiting.fetch_sub(text.len(), Ordering::Relaxed);
                }
            });
            let (open, closed) = channel::<()>();
            follow(child.stdout.take(), &handle, id, "output", open.clone());
            follow(child.stderr.take(), &handle, id, "error", open);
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
                let mut group = group.lock().unwrap();
                group.signal(libc::SIGKILL);
                group.id = 0;
                child.wait()
            };
            // What it wrote comes first, unless somebody else keeps the pipe.
            let _ = closed.recv_timeout(GRACE);
            tell(&handle, id, "exit", vec![], status.ok().and_then(|s| s.code()), || {});
        });
        process
    }

    /// Tells whether the program is going to get it.
    pub fn write(&self, text: &[u8]) -> bool {
        let Some(input) = &self.input else { return false };
        if self.waiting.load(Ordering::Relaxed) + text.len() > WAITING {
            return false;
        }
        self.waiting.fetch_add(text.len(), Ordering::Relaxed);
        input.send(text.to_vec()).is_ok()
    }

    /// The program finds the end of its input after what was written.
    pub fn close(&mut self) -> bool {
        self.input.take().is_some()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let mut group = self.group.lock().unwrap();
        group.stopped = true;
        if group.id == 0 {
            return;
        }
        group.signal(libc::SIGTERM);
        let group = self.group.clone();
        std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            group.lock().unwrap().signal(libc::SIGKILL);
        });
    }
}

/// Stops programs before the editor quits, which nothing survives.
pub fn stop_all(all: impl Iterator<Item = Process>) {
    let groups: Vec<_> = all.map(|p| p.group.clone()).collect();
    let begin = Instant::now();
    while groups.iter().any(|g| g.lock().unwrap().id != 0) && begin.elapsed() < GRACE / 4 {
        std::thread::sleep(Duration::from_millis(5));
    }
    groups.iter().for_each(|g| g.lock().unwrap().signal(libc::SIGKILL));
}

/// Reads on another thread. Goes on only when the plugin has seen the last
/// part, so that a program cannot fill the memory.
fn follow(
    pipe: Option<impl Read + Send + 'static>,
    handle: &Handle,
    id: i64,
    kind: &'static str,
    open: Sender<()>,
) {
    let (Some(mut pipe), handle) = (pipe, handle.clone()) else { return };
    std::thread::spawn(move || {
        let _open = open;
        let mut buffer = vec![0; 64 << 10];
        while let Ok(n @ 1..) = pipe.read(&mut buffer) {
            let (seen, was_seen) = sync_channel(1);
            tell(&handle, id, kind, buffer[..n].to_vec(), None, move || {
                let _ = seen.send(());
            });
            if was_seen.recv().is_err() {
                break;
            }
        }
    });
}

/// Gives news of a program to its plugin.
fn tell(
    handle: &Handle,
    id: i64,
    kind: &'static str,
    bytes: Vec<u8>,
    code: Option<i32>,
    then: impl FnOnce() + Send + 'static,
) {
    handle.post(move |app| {
        if let Some(host) = HOST.with_borrow(Weak::upgrade) {
            host.process_event(app, id, kind, &bytes, code);
        }
        then();
    });
}
