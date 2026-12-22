//! Installs and removes the Python that legacy plugins need.

use crate::{Host, packages, python, sha256, with_host};
use remex_editor::quick::{self, Item};
use remex_editor::{App, Effect};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Sublime Text runs plugins with the same version.
const RELEASE: &str = "https://github.com/astral-sh/python-build-standalone/releases/download/20241002";
#[cfg(target_arch = "aarch64")]
const FILE: (&str, &str) = (
    "cpython-3.8.20+20241002-aarch64-apple-darwin-install_only_stripped.tar.gz",
    "30ba44af64e599bde7307908393374bdcd99e185bf9b3c9de3f697f3fbe6bf8f",
);
#[cfg(not(target_arch = "aarch64"))]
const FILE: (&str, &str) = (
    "cpython-3.8.20+20241002-x86_64-apple-darwin-install_only_stripped.tar.gz",
    "375b6eead6c852cabbf3ccfd43dc4f6dd4c36381bf74c9a7910acb839fd5c57f",
);

const ABOUT: &str = "\
Install support for legacy plugins?

Plugins that were written for Sublime Text in Python are called legacy here. They run in a separate Python \
process that uses more memory, starts later, and can make the editor slower. Plugins written in Lua, themes, \
color schemes, syntaxes, snippets and key bindings do not need this.

It downloads Python 3.8 (17 MB, 55 MB on disk) from github.com/astral-sh/python-build-standalone.";

pub fn folder(app: &App) -> PathBuf {
    app.prefs.paths.local().join("Legacy Plugins")
}

pub fn ask(app: &mut App) {
    if python(app).is_some() {
        app.status(None, "Support for legacy plugins is installed");
        return;
    }
    let buttons = vec!["Install".to_owned(), "Cancel".to_owned()];
    app.effects.push(Effect::Ask(
        ABOUT.to_owned(),
        buttons,
        Box::new(|app, i| {
            if i == 0 {
                download(app);
            }
        }),
    ));
}

fn download(app: &mut App) {
    app.plugins.status = Some("installing Python…".into());
    app.redraw = true;
    let (folder, handle) = (folder(app), app.handle());
    std::thread::spawn(move || {
        let result = fetch(&folder);
        handle.post(move |app| {
            app.plugins.status = None;
            app.redraw = true;
            match result {
                Ok(()) => {
                    app.status(None, "Support for legacy plugins was installed");
                    with_host(|h| h.start(app));
                }
                Err(e) => {
                    let text = format!("Support for legacy plugins was not installed.\n\n{e}");
                    app.effects.push(Effect::Ask(text, vec!["OK".into()], Box::new(|_, _| {})));
                }
            }
        });
    });
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(format!("{program}: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// Downloads, checks and unpacks. Nothing is left behind if that fails.
pub fn fetch(folder: &Path) -> Result<(), String> {
    let (name, sum) = FILE;
    let new = folder.join("new");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(&new).map_err(|e| e.to_string())?;
    let archive = new.join("python.tar.gz");
    let result = (|| {
        let (to, from) = (archive.to_string_lossy(), format!("{RELEASE}/{name}"));
        run("/usr/bin/curl", &["-fsSL", "--proto", "=https", "--retry", "2", "-o", &to, &from])?;
        let file = std::fs::File::open(&archive).map_err(|e| e.to_string())?;
        if sha256::hex(file).map_err(|e| e.to_string())? != sum {
            return Err("the download is damaged, or not what it should be".to_owned());
        }
        run("/usr/bin/tar", &["-xzf", &to, "-C", &new.to_string_lossy()])?;
        let python = folder.join("python");
        let _ = std::fs::remove_dir_all(&python);
        std::fs::rename(new.join("python"), python).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&new);
    result
}

pub fn remove(app: &mut App) {
    let result = std::fs::remove_dir_all(folder(app));
    app.plugins.status = None;
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            app.status(None, &format!("Support for legacy plugins was not removed: {e}"));
        }
        _ => app.status(None, "Support for legacy plugins was removed"),
    }
}

/// Shows which packages are legacy.
pub fn list(app: &mut App, host: &Host) {
    let Some(w) = app.active_window else { return };
    let loaded = host.loaded();
    let state = |name: &str| {
        let own = loaded.iter().filter(|m| m.split('.').next() == Some(name)).count();
        match (host.is_running(), own) {
            (false, _) => "off, as Python is not installed".to_owned(),
            (true, 0) => "did not load, see the console".to_owned(),
            (true, 1) => "1 plugin".to_owned(),
            (true, n) => format!("{n} plugins"),
        }
    };
    let names = packages(app);
    let items = names.iter().map(|n| Item { details: state(n), annotation: "legacy".into(), ..Item::new(n) });
    let items: Vec<Item> = items.collect();
    if items.is_empty() {
        return app.status(None, "There are no legacy plugins");
    }
    let placeholder = "Legacy plugins run in Python and can slow the editor down";
    quick::show(app, w, placeholder, items, Box::new(|_, _| {}));
}
