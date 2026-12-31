//! Other programs of the desktop that open addresses and show dialogs.

use remex_editor::app::FileDialog;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const TOKENS: [&str; 2] = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"];

/// Takes what the desktop gave to this start out of the environment.
pub fn take_startup() -> Option<String> {
    let found = TOKENS.iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    // Safety: other threads only read the environment through the same library,
    // which locks it.
    TOKENS.iter().for_each(|k| unsafe { std::env::remove_var(k) });
    found
}

fn spawn(mut c: Command, token: Option<String>) -> bool {
    if let Some(t) = token {
        c.envs(TOKENS.map(|k| (k, &t)));
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = c.spawn() else { return false };
    // Somebody has to take note of its end.
    std::thread::spawn(move || child.wait());
    true
}

/// Opens an address or a path with the program for it.
pub fn open(what: &str, token: Option<String>) {
    for (program, args) in [("xdg-open", &[][..]), ("gio", &["open"]), ("kde-open", &[])] {
        let mut c = Command::new(program);
        c.args(args).arg(what);
        if spawn(c, token.clone()) {
            return;
        }
    }
    eprintln!("remex: there is no program to open {what}");
}

fn has(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|d| d.join(program).is_file())
}

/// Tells about an error when there is no window for it.
pub fn show_error(text: &str) {
    let mut c = Command::new("zenity");
    c.args(["--error", "--title=Remex", "--no-markup", "--text"]).arg(text);
    spawn(c, None);
}

/// A program that shows a dialog for files, if there is one.
pub fn dialog_command(d: &FileDialog) -> Option<Command> {
    let start = |directory: &Option<PathBuf>, name: &str| {
        let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        directory.clone().unwrap_or_else(home).join(name)
    };
    if has("kdialog") {
        let mut c = Command::new("kdialog");
        match d {
            FileDialog::Open { files, multiple, directory, .. } => {
                if *files && *multiple {
                    c.args(["--multiple", "--separate-output"]);
                }
                c.arg(if *files { "--getopenfilename" } else { "--getexistingdirectory" });
                c.arg(start(directory, ""));
            }
            FileDialog::Save { directory, name } => {
                c.arg("--getsavefilename").arg(start(directory, name));
            }
        }
        return Some(c);
    }
    if has("zenity") {
        let mut c = Command::new("zenity");
        c.args(["--file-selection", "--separator=\n"]);
        c.arg(match d {
            FileDialog::Open { files: true, .. } => "--title=Open File",
            FileDialog::Open { .. } => "--title=Open Folder",
            FileDialog::Save { .. } => "--title=Save File",
        });
        let mut name_arg = std::ffi::OsString::from("--filename=");
        match d {
            FileDialog::Open { files, multiple, directory, .. } => {
                if !files {
                    c.arg("--directory");
                }
                if *multiple {
                    c.arg("--multiple");
                }
                name_arg.push(start(directory, ""));
            }
            FileDialog::Save { directory, name } => {
                c.args(["--save", "--confirm-overwrite"]);
                name_arg.push(start(directory, name));
            }
        }
        c.arg(name_arg);
        return Some(c);
    }
    None
}

/// Waits for the user to choose. Nothing comes back if there was no choice.
pub fn run_dialog(mut c: Command) -> Vec<PathBuf> {
    let Ok(out) = c.stdin(Stdio::null()).stderr(Stdio::null()).output() else { return vec![] };
    if !out.status.success() {
        return vec![];
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect()
}
