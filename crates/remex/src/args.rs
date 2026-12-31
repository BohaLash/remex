//! The command line.

use remex_config::{Map, Value, json};
use remex_editor::files::{OpenFlags, parse_position};
use remex_editor::project::project_of;
use remex_editor::sidebar::{path_text, text_path};
use remex_editor::{App, Effect, ViewId};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const HELP: &str = "\
Usage: remex [OPTIONS] [FILE[:LINE[:COLUMN]] | FOLDER | -]...

A lightweight, fast text editor. With `-` it opens what it reads from its
input.

Options:
  -n, --new-window     Open a new window
  -a, --add            Add folders to the window in front
  -w, --wait           Wait until the files are closed
  -b, --background     Do not bring the editor to the front
      --launch-or-new-window
                       Open a new window if the editor is running
      --command CMD    Run a command, such as `goto_line {\"line\": 3}`
      --project FILE   Open a project
      --safe-mode      Start without the last session and without connecting
                       to an editor that is running
      --home FOLDER    Keep settings, packages and the session elsewhere
      --foreground     Stay connected to the terminal
  -v, --version        Print the version
  -h, --help           Print this help
";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    /// Where the input of the program is now.
    pub input: Option<PathBuf>,
    pub open: Vec<(PathBuf, Option<(usize, usize)>)>,
    pub commands: Vec<String>,
    pub new_window: bool,
    pub add: bool,
    pub wait: bool,
    pub background: bool,
    pub fresh: bool,
    pub foreground: bool,
    pub home: Option<PathBuf>,
    pub help: bool,
    pub version: bool,
}

/// What to do in the editor, sent as JSON to one that is running.
#[derive(Clone, Debug, PartialEq)]
pub struct Request(pub Value);

fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_owned())
}

/// Puts the input of the program into a file, since it may be very large.
fn save_input() -> Result<PathBuf, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let name = format!("remex-input-{}-{:x}.txt", std::process::id(), now.map_or(0, |t| t.subsec_nanos()));
    let path = std::env::temp_dir().join(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Others have no business with it.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let copy = options.open(&path).and_then(|mut f| std::io::copy(&mut std::io::stdin(), &mut f));
    copy.map(|_| path).map_err(|e| format!("cannot keep the input: {e}"))
}

impl Args {
    pub fn parse(list: impl Iterator<Item = OsString>) -> Result<Args, String> {
        let mut a = Args::default();
        let mut list = list;
        let mut only_files = false;
        while let Some(arg) = list.next() {
            let text = arg.to_string_lossy().into_owned();
            let mut value = |name: &str| list.next().ok_or(format!("{name} needs a value"));
            match text.as_str() {
                _ if only_files || !text.starts_with('-') => {
                    // A file whose name has colons goes first.
                    let whole = (text.starts_with("file:///"))
                        .then(|| remex_config::path_of_url(&text))
                        .flatten()
                        .unwrap_or_else(|| absolute(Path::new(&arg)));
                    a.open.push(match parse_position(&text) {
                        (file, Some(at)) if !whole.exists() => (absolute(Path::new(file)), Some(at)),
                        _ => (whole, None),
                    });
                }
                "-" => {
                    let input = save_input()?;
                    a.open.push((input.clone(), None));
                    a.input = Some(input);
                }
                "--" => only_files = true,
                "-n" | "--new-window" | "--launch-or-new-window" => a.new_window = true,
                // Known to `subl`: we never switch back to the terminal.
                "-s" | "--stay" => {}
                "-a" | "--add" => a.add = true,
                "-w" | "--wait" => a.wait = true,
                "-b" | "--background" => a.background = true,
                "--command" => {
                    let command = value("--command")?.to_string_lossy().into_owned();
                    if let Some((_, args)) = command.trim().split_once(char::is_whitespace) {
                        json::parse(args).map_err(|e| format!("{args}: {e}"))?;
                    }
                    a.commands.push(command);
                }
                "--project" => {
                    a.open.push((project_of(&absolute(Path::new(&value("--project")?))), None));
                }
                "--safe-mode" | "--fresh" => a.fresh = true,
                "--foreground" => a.foreground = true,
                "--home" => a.home = Some(absolute(Path::new(&value("--home")?))),
                "-v" | "--version" => a.version = true,
                "-h" | "--help" => a.help = true,
                // Given by the system to applications.
                t if t.starts_with("-psn_") => {}
                "-NSDocumentRevisionsDebugMode" | "-ApplePersistenceIgnoreState" => drop(list.next()),
                _ => return Err(format!("unknown option {text}")),
            }
        }
        Ok(a)
    }

    pub fn request(&self) -> Request {
        let mut m = Map::new();
        let open = self.open.iter().map(|(p, at)| {
            let (line, column) = at.unwrap_or_default();
            Value::Array(vec![path_text(p).as_str().into(), (line as i64).into(), (column as i64).into()])
        });
        m.insert("open", Value::Array(open.collect()));
        m.insert("commands", Value::Array(self.commands.iter().map(|c| c.as_str().into()).collect()));
        m.insert("new_window", self.new_window);
        m.insert("add", self.add);
        m.insert("wait", self.wait);
        m.insert("background", self.background);
        // Desktops only let those come to the front who can show one of these.
        let token = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].into_iter().find_map(|k| {
            // Some leave an empty one behind.
            std::env::var(k).ok().filter(|t| !t.is_empty())
        });
        if let Some(t) = token {
            m.insert("token", t);
        }
        Request(Value::Object(m))
    }
}

impl Request {
    /// Does what was asked for. `closed` is called when all files that were
    /// opened are closed again.
    /// `first` if this is what the program was started for.
    pub fn run(&self, app: &mut App, first: bool, closed: Option<Box<dyn FnOnce()>>) {
        let v = &self.0;
        let get = |k: &str| v.bool(k).unwrap_or(false);
        let open = v.get("open").map_or(&[][..], Value::items);
        let front = app.active_window.filter(|w| app.window(*w).is_some());
        // The first window of a new process is a new one as well.
        let is_unused =
            |w| app.window(w).is_some_and(|w| w.tabs().next().is_none() && w.side_bar.folders.is_empty());
        let mut window = match front {
            Some(w) if !get("new_window") || first && is_unused(w) => w,
            _ => app.new_window(),
        };
        let mut views: Vec<ViewId> = vec![];
        for item in open {
            let [path, line, column] = item.items() else { continue };
            let path = text_path(path.as_str().unwrap_or(""));
            let is_project = path.extension().is_some_and(|e| e == "sublime-project");
            if path.is_dir() || is_project {
                app.open_paths(window, &[path], get("add"));
                window = app.active_window.unwrap_or(window);
                continue;
            }
            let line = line.as_i64().unwrap_or(0) as usize;
            let at = (line > 0).then(|| (line, column.as_i64().unwrap_or(1).max(1) as usize));
            views.extend(app.open_file(window, &path, OpenFlags { at, ..OpenFlags::default() }));
        }
        for c in v.get("commands").map_or(&[][..], Value::items) {
            let text = c.as_str().unwrap_or("").trim();
            let (name, args) = text.split_once(char::is_whitespace).unwrap_or((text, "null"));
            app.run_in(Some(window), None, name, &json::parse(args).unwrap_or_default());
        }
        if !get("background") && !(open.is_empty() && front.is_none()) {
            app.activation = v.str("token").map(str::to_owned);
            app.effects.push(Effect::BringToFront(window));
        }
        if first {
            app.tell_mistakes();
        }
        if let Some(closed) = closed {
            app.when_closed(views, closed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Args {
        Args::parse(text.split(' ').map(OsString::from)).unwrap()
    }

    #[test]
    fn takes_what_subl_takes() {
        let folder = std::env::temp_dir().join(format!("remex-args-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("w.sublime-workspace");
        std::fs::write(&file, r#"{"project": "../p.sublime-project"}"#).unwrap();
        let a = parse(&format!("-s --launch-or-new-window --project {}", file.display()));
        assert!(a.new_window && a.open[0].0 == folder.join("../p.sublime-project"));
        std::fs::remove_dir_all(&folder).unwrap();
        let a = parse(&format!("--project {}", file.display()));
        assert_eq!(a.open[0].0, folder.join("w.sublime-project"));
    }

    #[test]
    fn reads_options() {
        let a = parse("-n --command foo /tmp/none.rs:12:3 -- -x");
        assert!(a.new_window && a.commands == ["foo"]);
        assert_eq!(a.open[0], ("/tmp/none.rs".into(), Some((12, 3))));
        assert!(a.open[1].0.ends_with("-x"));
        assert!(Args::parse(["--nope".into()].into_iter()).is_err());
        let text = json::to_string(&a.request().0);
        assert_eq!(json::parse(&text).unwrap(), a.request().0);
    }
}
