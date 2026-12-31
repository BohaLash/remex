//! Tells when files change, with inotify. That knows single folders only, so
//! that each one below a project has to be watched.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ffi::{CString, OsStr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// Folders that are watched at most. The first levels come first.
const MOST: usize = 30_000;
/// Changes that come so close are told together.
const PAUSE: Duration = Duration::from_millis(120);
/// How often folders are looked for that are gone.
const FIRST_LOOK: Duration = Duration::from_millis(100);
const LAST_LOOK: Duration = Duration::from_secs(20);

type Notify = Box<dyn Fn(Vec<PathBuf>) + Send>;

/// Folders to watch with all below them, and others without.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folders {
    pub deep: BTreeSet<PathBuf>,
    pub flat: BTreeSet<PathBuf>,
}

pub struct Watcher {
    folders: Folders,
    notify: Option<Notify>,
    orders: Option<(Sender<Folders>, OwnedFd)>,
}

impl Watcher {
    /// `notify` runs on a thread of the watcher.
    pub fn new(notify: Notify) -> Watcher {
        Watcher { folders: Folders::default(), notify: Some(notify), orders: None }
    }

    pub fn watch(&mut self, folders: Folders) {
        if folders == self.folders {
            return;
        }
        self.folders = folders.clone();
        if let Some(notify) = self.notify.take() {
            let (Some(inotify), Some(wake)) = (new_inotify(), crate::new_event()) else { return };
            let Ok(waits) = wake.try_clone() else { return };
            let (send, orders) = channel();
            let watched = Watched::new(inotify);
            let name = "watch".to_owned();
            let _ = std::thread::Builder::new()
                .name(name)
                .stack_size(256 << 10)
                .spawn(move || run(watched, orders, waits, notify));
            self.orders = Some((send, wake));
        }
        if let Some((send, wake)) = &self.orders {
            let _ = send.send(folders);
            crate::signal(wake.as_raw_fd());
        }
    }
}

/// A folder that is watched, by its number.
struct Folder {
    /// The number of the one it is in, or its whole path.
    parent: Option<i32>,
    name: Box<OsStr>,
    deep: bool,
}

struct Watched {
    inotify: OwnedFd,
    folders: HashMap<i32, Folder>,
    kept: Folders,
    full: bool,
    /// Folders that are gone, or were never there. They may come (back).
    lost: BTreeSet<PathBuf>,
    /// When to look for these again, and how long to wait after that.
    look: (Instant, Duration),
    /// Some events were lost.
    overflow: bool,
}

fn run(mut w: Watched, orders: Receiver<Folders>, wake: OwnedFd, notify: Notify) {
    let mut changed: Vec<PathBuf> = vec![];
    let mut last = Instant::now() - PAUSE;
    loop {
        let tell = (!changed.is_empty()).then(|| PAUSE.saturating_sub(last.elapsed()));
        let look = (!w.lost.is_empty()).then(|| w.look.0.saturating_duration_since(Instant::now()));
        let wait = tell.into_iter().chain(look).min().map_or(-1, |t| t.as_millis() as i32 + 1);
        let entry = |fd: RawFd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut fds = [entry(w.inotify.as_raw_fd()), entry(wake.as_raw_fd())];
        // Safety: there are two entries.
        unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) };
        if fds[1].revents != 0 {
            crate::clear(wake.as_raw_fd());
            let mut newest = None;
            loop {
                match orders.try_recv() {
                    Ok(f) => newest = Some(f),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(_) => return,
                }
            }
            if let Some(f) = newest {
                w.change(f);
            }
        }
        if fds[0].revents != 0 {
            w.read(&mut changed);
        }
        w.look_again(&mut changed);
        if !changed.is_empty() && last.elapsed() >= PAUSE {
            changed.sort();
            changed.dedup();
            notify(std::mem::take(&mut changed));
            last = Instant::now();
        }
    }
}

/// Of what git has, only its index and branches are of interest.
fn is_noise(path: &Path) -> bool {
    let mut parts = path.components().rev();
    let name = parts.next().map(|n| n.as_os_str());
    let in_git = parts.next().is_some_and(|p| p.as_os_str() == ".git");
    in_git && name.is_some_and(|n| n != "refs")
}

/// All that is watched with one of these ends with it.
fn new_inotify() -> Option<OwnedFd> {
    // Safety: it is checked before it is used.
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

impl Watched {
    fn new(inotify: OwnedFd) -> Watched {
        Watched {
            inotify,
            folders: HashMap::new(),
            kept: Folders::default(),
            full: false,
            lost: BTreeSet::new(),
            look: (Instant::now(), FIRST_LOOK),
            overflow: false,
        }
    }

    /// Watches one of the folders that were asked for.
    fn add_root(&mut self, path: &Path) -> bool {
        let deep = self.kept.deep.contains(path);
        let id = self.add(path, Folder { parent: None, name: path.as_os_str().into(), deep });
        if let Some(id) = id.filter(|_| deep) {
            self.add_below(id);
        }
        id.is_some()
    }

    fn lose(&mut self, path: PathBuf) {
        if self.kept.deep.contains(&path) || self.kept.flat.contains(&path) {
            self.lost.insert(path);
            self.look = (Instant::now() + FIRST_LOOK, FIRST_LOOK);
        }
    }

    /// Looks for folders that were gone, less often each time.
    fn look_again(&mut self, changed: &mut Vec<PathBuf>) {
        if self.lost.is_empty() || Instant::now() < self.look.0 {
            return;
        }
        for path in std::mem::take(&mut self.lost) {
            if self.add_root(&path) {
                // Anything in them may be different.
                changed.extend(self.folders.keys().map(|id| self.path(*id)).filter(|p| p.starts_with(&path)));
            } else {
                self.lost.insert(path);
            }
        }
        let pause = (self.look.1 * 2).min(LAST_LOOK);
        self.look = (Instant::now() + pause, pause);
    }

    /// Watches all anew.
    fn restart(&mut self) {
        let Some(inotify) = new_inotify() else { return };
        *self = Watched { kept: std::mem::take(&mut self.kept), ..Watched::new(inotify) };
        for path in self.kept.flat.iter().chain(&self.kept.deep).cloned().collect::<Vec<_>>() {
            if !self.add_root(&path) {
                self.lost.insert(path);
            }
        }
        self.look = (Instant::now() + FIRST_LOOK, FIRST_LOOK);
    }

    fn path(&self, id: i32) -> PathBuf {
        let mut names = vec![];
        let mut at = self.folders.get(&id);
        while let Some(f) = at {
            names.push(&*f.name);
            at = f.parent.and_then(|p| self.folders.get(&p));
        }
        names.into_iter().rev().collect()
    }

    fn add(&mut self, path: &Path, folder: Folder) -> Option<i32> {
        let name = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mask = libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO
            | libc::IN_CLOSE_WRITE
            | libc::IN_MODIFY
            | libc::IN_MOVE_SELF
            | libc::IN_ONLYDIR
            | libc::IN_EXCL_UNLINK
            // Only the folders that were asked for may be links.
            | if folder.parent.is_some() { libc::IN_DONT_FOLLOW } else { 0 };
        // Safety: the name ends with a zero.
        let id = unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), name.as_ptr(), mask) };
        if id < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSPC) && !self.full {
                self.full = true;
                eprintln!("remex: too many folders to watch, see fs.inotify.max_user_watches");
            }
            return None;
        }
        // A folder inside of another one that is watched already keeps its place.
        self.folders.entry(id).and_modify(|f| f.deep |= folder.deep).or_insert(folder);
        Some(id)
    }

    /// Watches all folders below one, level by level.
    fn add_below(&mut self, root: i32) {
        let mut next = VecDeque::from([root]);
        while let Some(id) = next.pop_front() {
            let path = self.path(id);
            let Ok(all) = std::fs::read_dir(&path) else { continue };
            for e in all.flatten() {
                if self.full || self.folders.len() >= MOST {
                    return;
                }
                if !e.file_type().is_ok_and(|t| t.is_dir()) || is_noise(&e.path()) {
                    continue;
                }
                let folder = Folder { parent: Some(id), name: e.file_name().into(), deep: true };
                next.extend(self.add(&e.path(), folder));
            }
        }
    }

    fn remove_below(&mut self, root: i32) {
        let is_below = |mut id: i32| loop {
            if id == root {
                return true;
            }
            match self.folders.get(&id).and_then(|f| f.parent) {
                Some(p) => id = p,
                None => return false,
            }
        };
        let gone: Vec<i32> = self.folders.keys().copied().filter(|id| is_below(*id)).collect();
        for id in gone {
            // Safety: only the number is passed.
            unsafe { libc::inotify_rm_watch(self.inotify.as_raw_fd(), id) };
            self.folders.remove(&id);
        }
    }

    fn change(&mut self, new: Folders) {
        let gone = |old: &BTreeSet<PathBuf>, new: &BTreeSet<PathBuf>| old.difference(new).next().is_some();
        // Some may be inside of others, so all start anew.
        if gone(&self.kept.deep, &new.deep) || gone(&self.kept.flat, &new.flat) {
            self.kept = new;
            return self.restart();
        }
        let old = std::mem::replace(&mut self.kept, new);
        let flat = self.kept.flat.difference(&old.flat);
        for path in flat.chain(self.kept.deep.difference(&old.deep)).cloned().collect::<Vec<_>>() {
            if !self.add_root(&path) {
                self.lose(path);
            }
        }
    }

    fn read(&mut self, changed: &mut Vec<PathBuf>) {
        #[repr(align(8))]
        struct Aligned([u8; 16384]);
        let mut all = Aligned([0; 16384]);
        loop {
            // Safety: the size is that of the array.
            let n = unsafe { libc::read(self.inotify.as_raw_fd(), all.0.as_mut_ptr().cast(), all.0.len()) };
            if n <= 0 {
                break;
            }
            let mut rest = &all.0[..n as usize];
            while rest.len() >= 16 {
                let int =
                    |at: usize| u32::from_ne_bytes([rest[at], rest[at + 1], rest[at + 2], rest[at + 3]]);
                let (id, mask, len) = (int(0) as i32, int(4), int(12) as usize);
                let name = &rest[16..16 + len];
                let name = OsStr::from_bytes(name.split(|b| *b == 0).next().unwrap_or(&[]));
                self.event(id, mask, name, changed);
                rest = &rest[16 + len..];
            }
        }
        if std::mem::take(&mut self.overflow) {
            // Anything may have changed.
            self.restart();
            changed.extend(self.folders.keys().map(|id| self.path(*id)));
        }
    }

    fn event(&mut self, id: i32, mask: u32, name: &OsStr, changed: &mut Vec<PathBuf>) {
        if mask & libc::IN_Q_OVERFLOW != 0 {
            self.overflow = true;
            return;
        }
        let Some((deep, is_root)) = self.folders.get(&id).map(|f| (f.deep, f.parent.is_none())) else {
            return;
        };
        if mask & (libc::IN_IGNORED | libc::IN_MOVE_SELF) != 0 {
            // What becomes of those inside of others is told by these.
            if is_root {
                let path = self.path(id);
                self.remove_below(id);
                self.lose(path);
            } else if mask & libc::IN_IGNORED != 0 {
                self.folders.remove(&id);
            }
            return;
        }
        let path = self.path(id).join(name);
        if mask & libc::IN_ISDIR != 0 && deep && !is_noise(&path) {
            if mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0 {
                let folder = Folder { parent: Some(id), name: name.into(), deep };
                if let Some(new) = self.add(&path, folder) {
                    self.add_below(new);
                    // What was made inside before it was watched.
                    let files = std::fs::read_dir(&path).into_iter().flatten().flatten();
                    changed.extend(files.map(|e| e.path()).take(1000));
                }
            } else if mask & libc::IN_MOVED_FROM != 0 {
                let of = |(i, f): (&i32, &Folder)| (f.parent == Some(id) && *f.name == *name).then_some(*i);
                if let Some(gone) = self.folders.iter().find_map(of) {
                    self.remove_below(gone);
                }
            }
        }
        // Text that is written in many small parts comes many times.
        if changed.last() != Some(&path) {
            changed.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Waits until a path is told.
    fn sees(from: &Receiver<Vec<PathBuf>>, path: &Path) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while let Ok(all) = from.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if all.iter().any(|p| p == path) {
                return true;
            }
        }
        false
    }

    #[test]
    fn tells_changes() {
        let dir = std::env::temp_dir().join(format!("remex-watch-{}", std::process::id()));
        let (deep, flat) = (dir.join("deep"), dir.join("flat"));
        fs::create_dir_all(deep.join("a/b")).unwrap();
        fs::create_dir_all(deep.join(".git/objects")).unwrap();
        fs::create_dir_all(flat.join("inner")).unwrap();
        let (send, told) = channel();
        let mut w = Watcher::new(Box::new(move |p| drop(send.send(p))));
        w.watch(Folders { deep: [deep.clone()].into(), flat: [flat.clone()].into() });
        std::thread::sleep(Duration::from_millis(100));

        fs::write(deep.join("a/b/file"), "x").unwrap();
        assert!(sees(&told, &deep.join("a/b/file")));
        fs::create_dir_all(deep.join("new/one")).unwrap();
        fs::write(deep.join("new/one/file"), "x").unwrap();
        assert!(sees(&told, &deep.join("new")));
        std::thread::sleep(Duration::from_millis(100));
        fs::rename(deep.join("new"), deep.join("old")).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        fs::write(deep.join("old/one/again"), "x").unwrap();
        assert!(sees(&told, &deep.join("old/one/again")));

        fs::write(flat.join("inner/file"), "x").unwrap();
        fs::write(deep.join(".git/objects/file"), "x").unwrap();
        fs::write(deep.join(".git/index"), "x").unwrap();
        fs::write(flat.join("file"), "x").unwrap();
        let mut all = vec![];
        while let Ok(p) = told.recv_timeout(Duration::from_millis(500)) {
            all.extend(p);
        }
        assert!(all.contains(&flat.join("file")) && all.contains(&deep.join(".git/index")));
        assert!(!all.contains(&flat.join("inner/file")) && !all.contains(&deep.join(".git/objects/file")));

        w.watch(Folders { deep: [].into(), flat: [flat.clone()].into() });
        std::thread::sleep(Duration::from_millis(100));
        fs::write(deep.join("a/other"), "x").unwrap();
        fs::remove_file(flat.join("file")).unwrap();
        assert!(sees(&told, &flat.join("file")));

        // One that is made again.
        fs::remove_dir_all(&flat).unwrap();
        fs::create_dir_all(&flat).unwrap();
        fs::write(flat.join("again"), "x").unwrap();
        assert!(sees(&told, &flat));
        fs::write(flat.join("more"), "x").unwrap();
        assert!(sees(&told, &flat.join("more")));
        w.watch(Folders { deep: [deep.clone()].into(), flat: [].into() });
        std::thread::sleep(Duration::from_millis(100));
        fs::rename(&deep, dir.join("moved")).unwrap();
        fs::create_dir_all(deep.join("c")).unwrap();
        assert!(sees(&told, &deep.join("c")));
        fs::write(deep.join("c/file"), "x").unwrap();
        assert!(sees(&told, &deep.join("c/file")));
        fs::remove_dir_all(&dir).unwrap();
    }
}
