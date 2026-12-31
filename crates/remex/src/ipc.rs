//! One editor for all calls of the program: later ones talk to it through a
//! socket in its own folder.

use crate::args::{Args, Request};
use remex_config::json;
use remex_editor::App;
use remex_editor::prefs::Paths;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

fn socket(paths: &Paths) -> PathBuf {
    paths.local().join("remex.sock")
}

/// Asks a running editor to do the work. Returns nothing if there is none.
pub fn hand_over(paths: &Paths, args: &Args) -> Option<ExitCode> {
    let mut s = UnixStream::connect(socket(paths)).ok()?;
    let line = json::to_string(&args.request().0) + "\n";
    s.write_all(line.as_bytes()).ok()?;
    let mut answer = String::new();
    // The editor closes the connection when it is done.
    s.read_to_string(&mut answer).ok()?;
    // While waiting the editor may also quit.
    Some(if args.wait || answer.starts_with("ok") { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// Listens for later calls.
pub fn listen(app: &mut App, paths: &Paths) {
    let path = socket(paths);
    let handle = app.handle();
    std::thread::spawn(move || {
        if UnixStream::connect(&path).is_ok() {
            return;
        }
        drop(std::fs::create_dir_all(path.parent().expect("inside of a folder")));
        drop(std::fs::remove_file(&path));
        let Ok(listener) = UnixListener::bind(&path) else { return };
        // Others on this computer must not control the editor.
        drop(std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)));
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
                    Request(v).run(app, closed);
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

/// Starts the program again without the terminal.
pub fn detach(args: &Args) -> bool {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut c = Command::new(exe);
    // The input was read already.
    let input = |a: std::ffi::OsString| match &args.input {
        Some(file) if a == "-" => file.clone().into_os_string(),
        _ => a,
    };
    c.arg("--foreground").args(std::env::args_os().skip(1).map(input)).env(crate::SAVE_MEMORY, "1");
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    c.spawn().is_ok()
}
