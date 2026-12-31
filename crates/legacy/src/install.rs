//! Installs and removes the Python that legacy plugins need.

use crate::{Host, packages, python, with_host};
use remex_config::zip::Zip;
use remex_config::{CURL, not_started, sha256};
use remex_editor::quick::{self, Item};
use remex_editor::{App, Effect};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Sublime Text runs plugins with the same version.
const RELEASE: &str = "https://github.com/astral-sh/python-build-standalone/releases/download/20261215";
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const FILE: (&str, &str) = (
    "cpython-3.14.11+20261215-aarch64-apple-darwin-install_only_stripped.tar.gz",
    "31560ea435133f1f81691492e56a84471e618ce242a835eb87e24c79c57c993c",
);
#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
const FILE: (&str, &str) = (
    "cpython-3.14.11+20261215-x86_64-apple-darwin-install_only_stripped.tar.gz",
    "9e108fdb39f20ebcd1e618c3ece8d34e9b98731429e5f81729c867e94604b191",
);
#[cfg(all(not(target_os = "macos"), target_arch = "aarch64"))]
const FILE: (&str, &str) = (
    "cpython-3.14.11+20261215-aarch64-unknown-linux-gnu-install_only_stripped.tar.gz",
    "0d5e1d3b73331d78d11d2d8653f20fb6efb1ac2fac62845cd7fdd87dc2da2758",
);
#[cfg(all(not(target_os = "macos"), not(target_arch = "aarch64")))]
const FILE: (&str, &str) = (
    "cpython-3.14.11+20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz",
    "af8720bd1e0d71d84f3da6cbf0d8ac93fc1bc381e868f173c880a3f134bd0b19",
);

/// Unpacks what was downloaded.
const TAR: &str = if cfg!(target_os = "macos") { "/usr/bin/tar" } else { "tar" };

/// Translates plugins that were made for Python 2.
const CONVERTER: (&str, &str) = (
    "https://files.pythonhosted.org/packages/78/62/088c808a2fc4a9f1b6499aee5e3c3c04bcada4a08caaa549f5d6843a676f/\
     fissix-26.10.29-py3-none-any.whl",
    "3cdd26fe5ab4f4435dbd84cc3a90641e3cffc8f15fd87a98e974af6fcfae163d",
);

const ABOUT: &str = "\
Install support for legacy plugins?

Plugins that were written for Sublime Text in Python are called legacy here. They run in a separate Python \
process that uses more memory, starts later, and can make the editor slower. Plugins written in Lua, themes, \
color schemes, syntaxes, snippets and key bindings do not need this.

It downloads Python 3.14 ({size}) from github.com/astral-sh/python-build-standalone, and fissix \
(0.2 MB) from pypi.org, which translates plugins that were made for Python 2.";

const TRANSLATE: &str = "\
Install what translates old plugins?

Plugins that were made for Python 2 can only run after they are translated. Their files are not changed.

It downloads fissix (0.2 MB) from pypi.org.";

const UPDATE: &str = "\
Update the Python of legacy plugins?

New versions of many plugins need Python 3.14, which Sublime Text uses as well. It replaces the older one. A few \
plugins that were made for Python 3.8 only stop working.

It downloads Python 3.14 ({size}) from github.com/astral-sh/python-build-standalone.";

pub fn folder(app: &App) -> PathBuf {
    app.prefs.paths.local().join("Legacy Plugins")
}

/// Was the installed Python downloaded by an older version of the editor?
pub fn is_old(app: &App) -> bool {
    let folder = folder(app).join("python");
    python(app).is_some_and(|p| p.starts_with(&folder)) && !folder.join("bin/python3.14").exists()
}

/// The folder of what translates old plugins.
pub fn converter(app: &App) -> PathBuf {
    folder(app).join("converter")
}

pub fn ask(app: &mut App) {
    let old = is_old(app);
    let there = python(app).is_some();
    if there && !old && converter(app).join("fissix").is_dir() {
        app.status(None, "Support for legacy plugins is installed");
        return;
    }
    let (text, button) = match (there, old) {
        (_, true) => (UPDATE, "Update"),
        (true, _) => (TRANSLATE, "Install"),
        _ => (ABOUT, "Install"),
    };
    let buttons = vec![button.to_owned(), "Cancel".to_owned()];
    let size = if cfg!(target_os = "macos") { "24 MB, 66 MB on disk" } else { "33 MB, 101 MB on disk" };
    app.effects.push(Effect::Ask(
        text.replace("{size}", size),
        buttons,
        Box::new(move |app, i| {
            if i == 0 {
                download(app, !there || old);
            }
        }),
    ));
}

fn download(app: &mut App, with_python: bool) {
    app.plugins.status = Some("installing support…".into());
    app.redraw = true;
    let (folder, handle) = (folder(app), app.handle());
    std::thread::spawn(move || {
        let python = if with_python { fetch(&folder) } else { Ok(()) };
        let result = python.and_then(|()| fetch_converter(&folder));
        handle.post(move |app| {
            app.plugins.status = None;
            app.redraw = true;
            match result {
                Ok(()) => {
                    app.status(None, "Support for legacy plugins was installed");
                    with_host(|h| h.restart(app));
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
    let out = Command::new(program).args(args).output().map_err(|e| not_started(program, &e))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(format!("{program}: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// Downloads Python.
pub fn fetch(folder: &Path) -> Result<(), String> {
    get(folder, &format!("{RELEASE}/{}", FILE.0), FILE.1, "python")
}

/// Downloads what translates plugins that were made for Python 2.
pub fn fetch_converter(folder: &Path) -> Result<(), String> {
    get(folder, CONVERTER.0, CONVERTER.1, "converter")
}

fn unzip(archive: &Path, to: &Path) -> std::io::Result<()> {
    let zip = Zip::open(archive).ok_or(std::io::ErrorKind::InvalidData)?;
    for name in zip.names().filter(|n| !n.ends_with('/')) {
        let is_inside = Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        let body = zip.read(name).filter(|_| is_inside).ok_or(std::io::ErrorKind::InvalidData)?;
        let file = to.join(name);
        std::fs::create_dir_all(file.parent().unwrap_or(to))?;
        std::fs::write(file, body)?;
    }
    Ok(())
}

/// Downloads, checks and unpacks an archive as `folder/name`. Nothing is left
/// behind if that fails.
fn get(folder: &Path, from: &str, sum: &str, name: &str) -> Result<(), String> {
    let new = folder.join("new");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(new.join("all")).map_err(|e| e.to_string())?;
    let archive = new.join("archive");
    let result = (|| {
        let (to, all) = (archive.to_string_lossy(), new.join("all"));
        run(CURL, &["-fsSL", "--proto", "=https", "--retry", "2", "-o", &to, from])?;
        let file = std::fs::File::open(&archive).map_err(|e| e.to_string())?;
        if sha256::hex(file).map_err(|e| e.to_string())? != sum {
            return Err("the download is damaged, or not what it should be".to_owned());
        }
        // Not every tar knows this kind, which wheels are.
        match from.ends_with(".whl") {
            true => unzip(&archive, &all).map_err(|e| e.to_string())?,
            false => run(TAR, &["-xf", &to, "-C", &all.to_string_lossy()])?,
        }
        // Some archives have everything in a folder with the same name.
        let inner = all.join(name);
        let _ = std::fs::remove_dir_all(folder.join(name));
        let from = if inner.is_dir() { inner } else { all };
        std::fs::rename(from, folder.join(name)).map_err(|e| e.to_string())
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
