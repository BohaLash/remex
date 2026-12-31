//! Folders of a project and their files as a tree.

use remex_config::{Map, Value};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub path: PathBuf,
    pub name: Option<String>,
    pub file_exclude: Vec<String>,
    pub file_include: Vec<String>,
    pub folder_exclude: Vec<String>,
    pub folder_include: Vec<String>,
    pub follow_symlinks: bool,
}

impl Folder {
    pub fn new(path: PathBuf) -> Folder {
        Folder { path, ..Folder::default() }
    }

    /// Reads an entry of `folders` in a project file.
    pub fn from_value(v: &Value, base: Option<&Path>) -> Option<Folder> {
        let path = expand_home(v.str("path")?);
        let path = if path.is_absolute() { path } else { clean(&base?.join(path)) };
        let list = |k| {
            v.get(k)
                .map_or(&[][..], Value::items)
                .iter()
                .filter_map(|s| Some(s.as_str()?.to_owned()))
                .collect()
        };
        Some(Folder {
            path,
            name: v.str("name").map(str::to_owned),
            file_exclude: list("file_exclude_patterns"),
            file_include: list("file_include_patterns"),
            folder_exclude: list("folder_exclude_patterns"),
            folder_include: list("folder_include_patterns"),
            follow_symlinks: v.bool("follow_symlinks").unwrap_or(false),
        })
    }

    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("path", path_text(&self.path));
        if let Some(n) = &self.name {
            m.insert("name", n.as_str());
        }
        for (k, list) in [
            ("file_exclude_patterns", &self.file_exclude),
            ("file_include_patterns", &self.file_include),
            ("folder_exclude_patterns", &self.folder_exclude),
            ("folder_include_patterns", &self.folder_include),
        ] {
            if !list.is_empty() {
                m.insert(k, Value::Array(list.iter().map(|s| s.as_str().into()).collect()));
            }
        }
        if self.follow_symlinks {
            m.insert("follow_symlinks", true);
        }
        Value::Object(m)
    }

    pub fn display_name(&self) -> String {
        let file = || self.path.file_name().map(|n| n.to_string_lossy().into_owned());
        self.name.clone().or_else(file).unwrap_or_else(|| self.path.display().to_string())
    }
}

pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            PathBuf::from(home).join(rest.trim_start_matches('/'))
        }
        _ => text_path(path),
    }
}

/// The path as it is kept in JSON. Bytes that are no text become characters that
/// nobody uses.
pub fn path_text(path: &Path) -> String {
    let mut out = String::new();
    for part in path.as_os_str().as_bytes().utf8_chunks() {
        out.push_str(part.valid());
        out.extend(part.invalid().iter().filter_map(|b| char::from_u32(NO_TEXT + u32::from(*b))));
    }
    out
}

const NO_TEXT: u32 = 0x10_FE00;

/// The path that [`path_text`] was made of.
pub fn text_path(text: &str) -> PathBuf {
    let byte = |c: char| u8::try_from((c as u32).wrapping_sub(NO_TEXT)).ok();
    if !text.contains(|c| byte(c).is_some()) {
        return text.into();
    }
    let mut out = vec![];
    for c in text.chars() {
        match byte(c) {
            Some(b) => out.push(b),
            None => out.extend(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    OsString::from_vec(out).into()
}

/// Resolves `.` and `..` by name only.
pub fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => drop(out.pop()),
            c => out.push(c),
        }
    }
    out
}

/// Which files are hidden, from settings and the project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    pub file_exclude: Vec<String>,
    pub folder_exclude: Vec<String>,
    /// Shown in the side bar, but skipped by searches and indexing.
    pub binary: Vec<String>,
}

impl Filters {
    pub fn hides(&self, folder: &Folder, path: &Path, is_dir: bool) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let rel = path.strip_prefix(&folder.path).unwrap_or(path).to_string_lossy();
        let any = |list: &[String]| list.iter().any(|p| pattern_matches(p, &name, &rel, path));
        if is_dir {
            any(&self.folder_exclude)
                || any(&folder.folder_exclude)
                || (!folder.folder_include.is_empty() && !any(&folder.folder_include))
        } else {
            any(&self.file_exclude)
                || any(&folder.file_exclude)
                || (!folder.file_include.is_empty() && !any(&folder.file_include))
        }
    }

    pub fn is_binary(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.binary.iter().any(|p| pattern_matches(p, &name, &name, path))
    }
}

/// Patterns without a slash apply to names. `//` starts at the project folder.
fn pattern_matches(pattern: &str, name: &str, rel: &str, full: &Path) -> bool {
    if let Some(p) = pattern.strip_prefix("//") {
        return glob(p.trim_end_matches('/'), rel);
    }
    if pattern.trim_end_matches('/').contains('/') {
        let p = pattern.trim_end_matches('/');
        return glob(p, &full.to_string_lossy())
            || glob(&format!("*/{p}"), &full.to_string_lossy())
            || glob(p, rel);
    }
    glob(pattern.trim_end_matches('/'), name)
}

/// `*` and `?` as in a shell, but `*` also matches slashes.
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            star = Some((si, sj + 1));
            i = si + 1;
            j = sj + 1;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// One row of the side bar.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    pub is_root: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SideBar {
    pub folders: Vec<Folder>,
    /// Open folders with what is in them.
    pub open: BTreeMap<PathBuf, Vec<Entry>>,
    pub selected: Option<PathBuf>,
    pub scroll: f64,
}

pub fn read_dir(folder: &Folder, dir: &Path, filters: &Filters) -> Vec<Entry> {
    let Ok(list) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<Entry> = list
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let kind = e.file_type().ok()?;
            let is_dir = kind.is_dir() || (kind.is_symlink() && path.is_dir());
            (!filters.hides(folder, &path, is_dir)).then_some(Entry { path, is_dir })
        })
        .collect();
    out.sort_by_cached_key(|e| {
        let name = e.path.file_name().unwrap_or_default().to_string_lossy();
        (!e.is_dir, name.to_lowercase(), name.into_owned())
    });
    out
}

impl SideBar {
    pub fn folder_of(&self, path: &Path) -> Option<&Folder> {
        self.folders.iter().filter(|f| path.starts_with(&f.path)).max_by_key(|f| f.path.as_os_str().len())
    }

    pub fn expand(&mut self, dir: &Path, filters: &Filters) {
        if let Some(f) = self.folder_of(dir).cloned() {
            self.open.insert(dir.to_owned(), read_dir(&f, dir, filters));
        }
    }

    pub fn toggle(&mut self, dir: &Path, filters: &Filters) {
        if self.open.remove(dir).is_none() {
            self.expand(dir, filters);
        }
    }

    /// Reads all open folders again.
    pub fn refresh(&mut self, filters: &Filters) {
        for dir in self.open.keys().cloned().collect::<Vec<_>>() {
            if dir.is_dir() {
                self.expand(&dir, filters);
            } else {
                self.open.remove(&dir);
            }
        }
    }

    /// Opens all folders above a file and selects it.
    pub fn reveal(&mut self, path: &Path, filters: &Filters) -> bool {
        let Some(root) = self.folder_of(path).map(|f| f.path.clone()) else { return false };
        for dir in path.ancestors().skip(1).take_while(|d| d.starts_with(&root)).collect::<Vec<_>>() {
            if !self.open.contains_key(dir) {
                self.expand(dir, filters);
            }
        }
        self.selected = Some(path.to_owned());
        true
    }

    pub fn rows(&self) -> Vec<TreeRow> {
        fn add(bar: &SideBar, entries: &[Entry], depth: usize, out: &mut Vec<TreeRow>) {
            for e in entries {
                let inside = bar.open.get(&e.path).filter(|_| e.is_dir);
                let name = e.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let (path, is_dir, expanded) = (e.path.clone(), e.is_dir, inside.is_some());
                out.push(TreeRow { path, name, depth, is_dir, expanded, is_root: false });
                add(bar, inside.map_or(&[], Vec::as_slice), depth + 1, out);
            }
        }
        let mut out = Vec::new();
        for f in &self.folders {
            let inside = self.open.get(&f.path);
            out.push(TreeRow {
                path: f.path.clone(),
                name: f.display_name(),
                depth: 0,
                is_dir: true,
                expanded: inside.is_some(),
                is_root: true,
            });
            add(self, inside.map_or(&[], Vec::as_slice), 1, &mut out);
        }
        out
    }
}
