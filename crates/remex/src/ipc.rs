//! One editor for all calls of the program: later ones talk to it through a
//! socket in its own folder.

use crate::args::{Args, Request};
use remex_config::json;
use remex_editor::App;
use remex_editor::prefs::Paths;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

const SOCKET: &str = "remex.sock";

/// How long another editor may need to start or to answer.
const PATIENCE: Duration = Duration::from_secs(10);

/// The socket. Its address may only have about 100 bytes, so that a long one
/// goes through a folder that is open.
struct Socket {
    path: PathBuf,
    _folder: Option<File>,
}

impl Socket {
    fn new(paths: &Paths) -> Socket {
        let path = paths.local().join(SOCKET);
        if path.as_os_str().len() > 100
            && let Ok(folder) = File::open(paths.local())
        {
            let short = PathBuf::from(format!("/proc/self/fd/{}/{SOCKET}", folder.as_raw_fd()));
            if cfg!(target_os = "linux") {
                return Socket { path: short, _folder: Some(folder) };
            }
        }
        Socket { path, _folder: None }
    }

    fn connect(&self) -> Option<UnixStream> {
        UnixStream::connect(&self.path).ok()
    }
}

/// Asks a running editor to do the work. Returns nothing if there is none.
pub fn hand_over(paths: &Paths, args: &Args) -> Option<ExitCode> {
    let mut s = Socket::new(paths).connect()?;
    let line = json::to_string(&args.request().0) + "\n";
    s.write_all(line.as_bytes()).ok()?;
    if !args.wait {
        drop(s.set_read_timeout(Some(PATIENCE)));
    }
    let mut answer = String::new();
    // The editor closes the connection when it is done.
    match s.read_to_string(&mut answer) {
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            eprintln!("remex: the editor that is running does not answer");
            return Some(ExitCode::FAILURE);
        }
        r => drop(r.ok()?),
    }
    // While waiting the editor may also quit.
    Some(if args.wait || answer.starts_with("ok") { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// Makes sure that there is only one editor: two would write the same session.
/// If another one starts or quits at this moment, this waits for it. Returns
/// something if that one did the work.
pub fn become_first(paths: &Paths, args: &Args) -> Option<ExitCode> {
    drop(std::fs::create_dir_all(paths.local()));
    let lock = OpenOptions::new().create(true).append(true).open(paths.local().join("remex.lock")).ok()?;
    let end = Instant::now() + PATIENCE;
    while lock.try_lock().is_err() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        if let Some(code) = hand_over(paths, args) {
            return Some(code);
        }
    }
    // It is held as long as the program runs.
    std::mem::forget(lock);
    None
}

/// Listens for later calls.
pub fn listen(app: &mut App, paths: &Paths) {
    let (local, paths) = (paths.local(), paths.clone());
    let handle = app.handle();
    std::thread::spawn(move || {
        drop(std::fs::create_dir_all(local));
        let socket = Socket::new(&paths);
        if socket.connect().is_some() {
            return;
        }
        drop(std::fs::remove_file(&socket.path));
        let Ok(listener) = UnixListener::bind(&socket.path) else { return };
        // Others on this computer must not control the editor.
        drop(std::fs::set_permissions(&socket.path, std::fs::Permissions::from_mode(0o600)));
        for mut stream in listener.incoming().flatten() {
            let handle = handle.clone();
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(&stream).take(1 << 24);
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let Ok(v) = json::parse(&line) else { return };
                let wait = v.bool("wait").unwrap_or(false);
                handle.post(move |app| {
                    let closed = wait.then(|| -> Box<dyn FnOnce()> {
                        let mut stream = stream.try_clone().expect("the connection is open");
                        Box::new(move || drop(stream.write_all(b"ok\n")))
                    });
                    Request(v).run(app, false, closed);
                    if !wait {
                        drop(stream.write_all(b"ok\n"));
                    }
                });
            });
        }
    });
}

pub fn from_terminal() -> bool {
    // Safety: these only ask about this process.
    unsafe { libc::getppid() != 1 && libc::isatty(2) == 1 }
}

/// Starts the program again without the terminal, and waits until it runs or
/// says why it does not.
pub fn detach(paths: &Paths, args: &Args) -> Option<ExitCode> {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(std::env::current_exe().ok()?);
    // The input was read already.
    let input = |a: std::ffi::OsString| match &args.input {
        Some(file) if a == "-" => file.clone().into_os_string(),
        _ => a,
    };
    c.arg("--foreground");
    if args.wait {
        c.arg("--home").arg(&paths.root);
    } else {
        c.args(std::env::args_os().skip(1).map(input));
    }
    c.env(crate::SAVE_MEMORY, "1").env(crate::STARTED, "1");
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0);
    let mut child = c.spawn().ok()?;
    let mut told = String::new();
    drop(child.stderr.take()?.read_to_string(&mut told));
    // It lets go of the pipe when it runs, or ends.
    let end = Instant::now() + Duration::from_millis(if told.is_empty() { 0 } else { 1000 });
    loop {
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => {
                eprint!("{told}");
                return Some(ExitCode::FAILURE);
            }
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    if !args.wait {
        return Some(ExitCode::SUCCESS);
    }
    // Now there is one that can tell when the files are closed.
    let end = Instant::now() + PATIENCE;
    while Instant::now() < end {
        if let Some(code) = hand_over(paths, args) {
            return Some(code);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// The terminal that started this editor need not wait any longer.
pub fn let_go() {
    if let Ok(null) = OpenOptions::new().write(true).open("/dev/null") {
        // Safety: both are open.
        unsafe { libc::dup2(null.as_raw_fd(), 2) };
    }
}
