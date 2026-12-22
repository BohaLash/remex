//! Copies packages and settings from Sublime Text.

use crate::app::App;
use crate::{Effect, WindowId};
use remex_config::Value;
use std::io;
use std::path::{Path, PathBuf};

/// What is copied. `Lib` has the libraries of legacy plugins.
const PARTS: [&str; 3] = ["Packages", "Installed Packages", "Lib"];

/// Where Sublime Text keeps its data, if it was ever used here.
fn source() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let places = ["Library/Application Support/Sublime Text", "Library/Application Support/Sublime Text 3"];
    let linux = [".config/sublime-text", ".config/sublime-text-3"];
    places.iter().chain(&linux).map(|p| home.join(p)).find(|p| p.join("Packages").is_dir())
}

pub fn ask(app: &mut App, w: WindowId, args: &Value) {
    let Some(from) = args.str("folder").map(PathBuf::from).or_else(source) else {
        return app.status(Some(w), "Sublime Text has no packages here");
    };
    let count = |part: &str| std::fs::read_dir(from.join(part)).map_or(0, |d| d.flatten().count());
    let packages = count(PARTS[0]) + count(PARTS[1]);
    let text = format!(
        "Copy {packages} packages, with your settings, from {}?\n\nNothing there changes, and what you \
         already have in Remex stays as it is.",
        from.display()
    );
    let done = move |app: &mut App, choice: usize| {
        if choice == 0 {
            start(app, w, from);
        }
    };
    app.effects.push(Effect::Ask(text, vec!["Copy".into(), "Cancel".into()], Box::new(done)));
}

fn start(app: &mut App, w: WindowId, from: PathBuf) {
    let (to, handle) = (app.prefs.paths.root.clone(), app.handle());
    app.status(Some(w), "Copying packages…");
    std::thread::spawn(move || {
        let mut copied = 0;
        let result = PARTS.iter().try_for_each(|p| copy(&from.join(p), &to.join(p), &mut copied));
        handle.post(move |app| {
            app.reload_packages();
            match result {
                Ok(()) => app.status(Some(w), &format!("Copied {copied} files from Sublime Text")),
                Err(e) => app.status(Some(w), &format!("Not everything was copied: {e}")),
            }
        });
    });
}

/// Copies what is not there yet.
fn copy(from: &Path, to: &Path, copied: &mut usize) -> io::Result<()> {
    if !from.exists() {
        return Ok(());
    }
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            // Links to folders may lead anywhere, even back to here.
            let link = e.file_type()?.is_symlink() && e.path().is_dir();
            if link {
                #[cfg(unix)]
                if std::fs::symlink_metadata(to.join(e.file_name())).is_err() {
                    std::os::unix::fs::symlink(e.path().canonicalize()?, to.join(e.file_name()))?;
                }
            } else if e.file_name() != ".DS_Store" {
                copy(&e.path(), &to.join(e.file_name()), copied)?;
            }
        }
    } else if from.is_file() && !to.exists() {
        std::fs::copy(from, to)?;
        *copied += 1;
    }
    Ok(())
}
