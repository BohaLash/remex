//! The variables of the user's shell. macOS does not give them to applications
//! that start from the Dock, so programs such as `node` would not be found.

use crate::App;
use remex_config::Value;
use std::ffi::OsString;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

type Vars = Vec<(String, String)>;

static VARS: OnceLock<Vars> = OnceLock::new();
static BEGIN: OnceLock<Instant> = OnceLock::new();

/// Shells that take longer have a problem.
const LIMIT: Duration = Duration::from_secs(5);
/// What the files of the shell print comes before this.
const MARK: &str = "remex-environment";

/// Asks the shell on another thread, the first time that this is called.
pub fn load(app: &App) {
    let shell = match app.prefs.settings_file("Preferences.sublime-settings").get("shell_environment") {
        Some(Value::Bool(false)) => None,
        Some(Value::Str(s)) => Some(OsString::from(s)),
        // Who starts the editor in a terminal gives it all variables.
        _ if std::env::var_os("SHLVL").is_some() => None,
        _ => std::env::var_os("SHELL"),
    };
    let shell = shell.filter(|_| cfg!(target_os = "macos"));
    if BEGIN.set(Instant::now()).is_err() {
        return;
    }
    match shell {
        Some(s) => drop(std::thread::spawn(move || VARS.set(ask(s).unwrap_or_default()))),
        None => drop(VARS.set(vec![])),
    }
}

/// Is the answer there, or not worth waiting for?
pub fn is_ready() -> bool {
    VARS.get().is_some() || BEGIN.get().is_none_or(|b| b.elapsed() > LIMIT)
}

/// Waits for the variables, which takes a moment only if the shell was asked
/// just now.
fn wait() {
    while !is_ready() {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Gives the variables to a program.
pub fn give(command: &mut Command) {
    wait();
    command.envs(VARS.get().into_iter().flatten().map(|(k, v)| (k, v)));
}

/// A variable as programs get it, or an empty text.
pub fn var(name: &str) -> String {
    let own = VARS.get().and_then(|v| v.iter().find(|(k, _)| k == name));
    own.map_or_else(|| std::env::var(name).unwrap_or_default(), |(_, v)| v.clone())
}

/// Where a program is, by its name or its whole path; `~` is the home folder.
/// It is not looked for in any of the folders of `outside`, nor in places that
/// depend on the current folder. Waits like [`give`].
pub fn find_program(name: &str, outside: &[PathBuf]) -> Option<PathBuf> {
    wait();
    let is_program =
        |p: &Path| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        let home = name.strip_prefix("~/").map(|rest| Path::new(&var("HOME")).join(rest));
        return Some(home.unwrap_or_else(|| name.into())).filter(|p| p.is_absolute() && is_program(p));
    }
    // The one of macOS only asks to install the real one, if that is missing.
    let is_fake = |d: &Path| cfg!(target_os = "macos") && name == "git" && d == Path::new("/usr/bin");
    let more = [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/Library/Developer/CommandLineTools/usr/bin",
        "/Applications/Xcode.app/Contents/Developer/usr/bin",
    ];
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let outside: Vec<PathBuf> = outside.iter().map(|p| real(p)).collect();
    let allowed = |p: &Path| !outside.iter().any(|o| p.starts_with(o));
    let path = var("PATH");
    (std::env::split_paths(&path).filter(|d| d.is_absolute() && !is_fake(d)))
        .chain(more.map(PathBuf::from))
        .map(|d| d.join(name))
        // Neither the link nor what it leads to may be there.
        .find(|p| is_program(p) && allowed(&real(p)) && p.parent().is_some_and(|d| allowed(&real(d))))
}

fn ask(shell: OsString) -> Option<Vars> {
    // Old versions of macOS cannot end the lines with a zero.
    let script = format!("echo; echo {MARK}; /usr/bin/env -0 2>/dev/null || /usr/bin/env");
    let mut child = Command::new(shell)
        .args(["-l", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut bytes = vec![];
        drop(out.read_to_end(&mut bytes));
        drop(tx.send(bytes));
    });
    let bytes = rx.recv_timeout(LIMIT);
    if bytes.is_err() {
        drop(child.kill());
    }
    drop(child.wait());
    Some(parse(&String::from_utf8_lossy(&bytes.ok()?)))
}

fn parse(text: &str) -> Vars {
    let Some((_, text)) = text.split_once(&format!("\n{MARK}\n")) else { return vec![] };
    let zero = text.contains('\0');
    let mut vars: Vars = vec![];
    for part in text.split(if zero { '\0' } else { '\n' }) {
        let is_name = |k: &str| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        match part.split_once('=').filter(|(k, _)| zero && !k.is_empty() || is_name(k)) {
            Some((k, v)) => vars.push((k.to_owned(), v.to_owned())),
            // A value of several lines
            None if !zero && !part.is_empty() => {
                if let Some((_, v)) = vars.last_mut() {
                    v.push('\n');
                    v.push_str(part);
                }
            }
            None => {}
        }
    }
    // These are about the shell itself.
    vars.retain(|(k, _)| !["_", "SHLVL", "PWD", "OLDPWD"].contains(&k.as_str()));
    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_of_a_shell() {
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        let zero = format!("hello\nA=no\n\n{MARK}\nPATH=/a:/b\0SHLVL=1\0TEXT=x=1\nB=2\0");
        assert_eq!(parse(&zero), [pair("PATH", "/a:/b"), pair("TEXT", "x=1\nB=2")]);
        let lines = format!("\n{MARK}\nPATH=/a:/b\nTEXT=one\n two\nPWD=/\n");
        assert_eq!(parse(&lines), [pair("PATH", "/a:/b"), pair("TEXT", "one\n two")]);
        assert_eq!(parse("PATH=/a\n"), []);
    }

    #[test]
    fn programs_are_found() {
        assert!(find_program("sh", &[]).is_some_and(|p| p.is_absolute()));
        assert_eq!(find_program("/bin/sh", &[]), Some("/bin/sh".into()));
        for name in ["", "bin/sh", "../bin/sh", "no-such-program", "etc"] {
            assert_eq!(find_program(name, &[]), None, "{name}");
        }
        // Also not through a link such as /bin.
        assert_eq!(find_program("sh", &["/bin".into(), "/usr".into()]), None);
    }

    #[test]
    #[cfg(unix)]
    fn a_shell_answers() {
        let vars = ask("/bin/sh".into()).unwrap();
        assert!(vars.iter().any(|(k, v)| k == "PATH" && !v.is_empty()), "{vars:?}");
        assert!(ask("/no/such/shell".into()).is_none());
    }
}
