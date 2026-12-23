//! What Git has of a file, to compare the text with. Git runs in the
//! background and only when something changed.

use crate::app::App;
use crate::cmd_diff;
use crate::files;
use crate::view::ViewId;
use remex_text::source::Stamp;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// What the text of Git depends on.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    file: PathBuf,
    /// Where the repository keeps its data.
    dir: PathBuf,
    head: bool,
    stamps: [Option<Stamp>; 3],
}

#[derive(Default)]
pub struct State {
    seen: Option<Seen>,
    asked: u64,
}

impl State {
    /// The folder with the data of the repository.
    pub fn dir(&self) -> Option<&Path> {
        self.seen.as_ref().map(|s| &*s.dir)
    }

    /// Asks again even if nothing seems to have changed.
    pub fn forget(&mut self) {
        self.seen = None;
    }
}

impl App {
    /// Finds out whether Git has another text for a file now.
    pub fn check_git(&mut self, view: ViewId) {
        let head = self.view(view).settings.str("git_diff_target") == Some("head");
        let on = cmd_diff::is_on(self, view);
        let handle = self.handle();
        let b = self.buffer_mut(view);
        let (Some(file), true) = (b.file.clone(), on && b.huge.is_none() && b.rope.len() <= cmd_diff::MAX)
        else {
            return;
        };
        b.git.asked += 1;
        let (id, asked, encoding, before) = (b.id, b.git.asked, b.encoding, b.git.seen.clone());
        std::thread::spawn(move || {
            let seen = look(&file, head);
            if seen == before {
                return;
            }
            let text = seen.as_ref().and_then(read).map(|bytes| files::rope_of(bytes, encoding).0);
            handle.post(move |app| {
                let Some(b) = app.buffers.get_mut(&id).filter(|b| b.git.asked == asked) else { return };
                b.git.seen = seen;
                b.set_reference(|r| r.git = text);
                app.redraw = true;
            });
        });
    }

    /// The settings about it have changed.
    pub(crate) fn compare_again(&mut self, view: ViewId) {
        self.buffer_mut(view).set_reference(|_| {});
        self.check_git(view);
    }

    /// Something in the folders where Git keeps its data has changed.
    pub(crate) fn git_changed(&mut self, paths: &[PathBuf]) {
        let shown: Vec<ViewId> = (self.windows.iter())
            .flat_map(|w| w.groups.iter().filter_map(|g| g.active))
            .filter(|v| {
                self.buffer(*v).git.dir().is_some_and(|d| {
                    paths.iter().any(|p| p.starts_with(d) || p.components().any(|c| c.as_os_str() == ".git"))
                })
            })
            .collect();
        for v in shown {
            self.check_git(v);
        }
    }
}

fn look(file: &Path, head: bool) -> Option<Seen> {
    // Git does not follow links, it keeps them.
    let file = file.canonicalize().ok()?;
    let dir = file.ancestors().skip(1).map(|d| d.join(".git")).find(|d| d.exists())?;
    let dir = if dir.is_dir() {
        dir
    } else {
        // Other working copies of a repository have a file that names the folder.
        let text = std::fs::read_to_string(&dir).ok()?;
        dir.parent()?.join(text.strip_prefix("gitdir:")?.trim())
    };
    let stamp = |name: &str| Stamp::read(&dir.join(name)).ok();
    let stamps = [stamp("index"), stamp("HEAD"), stamp("logs/HEAD")];
    Some(Seen { file, dir, head, stamps })
}

/// The content of a file for Git, or nothing if it does not have it.
fn read(seen: &Seen) -> Option<Vec<u8>> {
    let object = format!("{}:./{}", if seen.head { "HEAD" } else { "" }, seen.file.file_name()?.to_str()?);
    let output = Command::new(program()?)
        // Nothing that a repository brings along may run.
        .args(["-c", "core.fsmonitor=false", "cat-file", "blob", &object])
        .current_dir(seen.file.parent()?)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let is_other = output.stdout.starts_with(b"version https://git-lfs.github.com/");
    (output.status.success() && !is_other && output.stdout.len() <= cmd_diff::MAX).then_some(output.stdout)
}

fn program() -> Option<&'static Path> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND.get_or_init(find).as_deref()
}

fn find() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // The one of macOS only asks to install the real one, if that is missing.
    let is_fake = |d: &PathBuf| cfg!(target_os = "macos") && d == Path::new("/usr/bin");
    let more = [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/Library/Developer/CommandLineTools/usr/bin",
        "/Applications/Xcode.app/Contents/Developer/usr/bin",
    ];
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    (std::env::split_paths(&path).filter(|d| d.is_absolute() && !is_fake(d)))
        .chain(more.map(PathBuf::from))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}
