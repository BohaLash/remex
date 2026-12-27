//! Lookup of package resources such as `Packages/Python/Python.sublime-syntax`.
//!
//! A package can come from the archive bundled with the app, from an archive
//! that was installed, and from a folder; files in later sources override those
//! of the same name in earlier ones.

use crate::value::Value;
use crate::zip::Zip;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

struct Package {
    name: String,
    bundled: bool,
    zip: Option<Zip>,
    dir: Option<PathBuf>,
    /// Files below `dir`, relative with forward slashes, sorted.
    dir_files: Vec<String>,
    listed: OnceLock<Vec<String>>,
}

#[derive(Default)]
pub struct Packages {
    /// In load order: `Default`, then by name, then `User`.
    packages: Vec<Package>,
    bundled: Option<Arc<Zip>>,
    bundled_names: Vec<String>,
}

fn load_rank(name: &str) -> (u8, String) {
    let rank = match name {
        "Default" => 0,
        "User" => 2,
        _ => 1,
    };
    (rank, name.to_lowercase())
}

fn walk(root: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
    let Ok(dir) = std::fs::read_dir(root.join(rel)) else { return };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if matches!(name.as_str(), ".git" | ".hg" | ".svn" | "node_modules" | "__pycache__" | ".DS_Store") {
            continue;
        }
        let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        // `metadata` follows symlinks: linking a package folder is common.
        match std::fs::metadata(e.path()) {
            Ok(m) if m.is_dir() && depth < 8 => walk(root, &path, depth + 1, out),
            Ok(m) if m.is_file() => out.push(path),
            _ => {}
        }
    }
}

impl Packages {
    /// Indexes all sources. `bundled` holds files named `Package/file`.
    pub fn load(bundled: Option<Arc<Zip>>, installed: &Path, loose: &Path, ignored: &[String]) -> Packages {
        Packages::load_all(bundled, &[(installed, ".sublime-package")], loose, ignored)
    }

    /// The same with several folders of archives, each with how their names
    /// end. Of two archives for one package the later one counts.
    pub fn load_all(
        bundled: Option<Arc<Zip>>,
        archives: &[(&Path, &str)],
        loose: &Path,
        ignored: &[String],
    ) -> Packages {
        let mut p = Packages { packages: vec![], bundled, bundled_names: vec![] };
        if let Some(z) = &p.bundled {
            let mut last = "";
            for name in z.names().filter_map(|n| n.split_once('/')).map(|n| n.0) {
                if name != last {
                    p.bundled_names.push(name.to_owned());
                    last = name;
                }
            }
        }
        for name in p.bundled_names.clone() {
            p.entry(&name).bundled = true;
        }
        for (folder, end) in archives {
            for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let file = e.file_name().to_string_lossy().into_owned();
                if let Some(name) = file.strip_suffix(end) {
                    match Zip::open(&e.path()) {
                        Some(z) => p.entry(name).zip = Some(z),
                        None => eprintln!("remex: cannot read package {}", e.path().display()),
                    }
                }
            }
        }
        for e in std::fs::read_dir(loose).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !e.path().is_dir() {
                continue;
            }
            let mut files = Vec::new();
            walk(&e.path(), "", 0, &mut files);
            files.sort();
            let pkg = p.entry(&name);
            pkg.dir = Some(e.path());
            pkg.dir_files = files;
        }
        p.packages.retain(|x| !ignored.contains(&x.name));
        p.packages.sort_by_cached_key(|x| load_rank(&x.name));
        p
    }

    fn entry(&mut self, name: &str) -> &mut Package {
        let i = self.packages.iter().position(|p| p.name == name).unwrap_or_else(|| {
            self.packages.push(Package {
                name: name.to_owned(),
                bundled: false,
                zip: None,
                dir: None,
                dir_files: vec![],
                listed: OnceLock::new(),
            });
            self.packages.len() - 1
        });
        &mut self.packages[i]
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.packages.iter().map(|p| p.name.as_str())
    }

    /// Packages that did not ship with the app, except `User`.
    pub fn third_party(&self) -> impl Iterator<Item = &str> {
        self.packages.iter().filter(|p| !p.bundled && p.name != "User").map(|p| p.name.as_str())
    }

    /// Where a package lives on disk: its folder, if it has one.
    pub fn dir(&self, package: &str) -> Option<&Path> {
        self.packages.iter().find(|p| p.name == package)?.dir.as_deref()
    }

    /// Files of all sources, sorted. They are only listed once.
    fn files<'a>(&'a self, p: &'a Package) -> &'a [String] {
        p.listed.get_or_init(|| {
            let mut files: Vec<String> = p.dir_files.clone();
            if let Some(z) = &p.zip {
                files.extend(z.names().map(str::to_owned));
            }
            if let (true, Some(z)) = (p.bundled, &self.bundled) {
                let inside = |n: &str| n.strip_prefix(p.name.as_str())?.strip_prefix('/').map(str::to_owned);
                files.extend(z.names().filter_map(inside));
            }
            files.sort_unstable();
            files.dedup();
            files
        })
    }

    fn split<'a>(&self, path: &'a str) -> Option<(&Package, &'a str)> {
        let (package, file) = path.strip_prefix("Packages/")?.split_once('/')?;
        Some((self.packages.iter().find(|p| p.name == package)?, file))
    }

    pub fn contains(&self, path: &str) -> bool {
        self.split(path)
            .is_some_and(|(p, file)| self.files(p).binary_search_by(|f| f.as_str().cmp(file)).is_ok())
    }

    /// Does a file come with the app, without a replacement by the user?
    pub fn is_bundled(&self, path: &str) -> bool {
        self.split(path).is_some_and(|(p, file)| {
            p.bundled
                && p.dir_files.binary_search_by(|f| f.as_str().cmp(file)).is_err()
                && !p.zip.as_ref().is_some_and(|z| z.names().any(|n| n == file))
        })
    }

    /// All files of a package, relative to it.
    pub fn package_files(&self, package: &str) -> Vec<String> {
        let p = self.packages.iter().find(|p| p.name == package);
        p.map_or(vec![], |p| self.files(p).to_vec())
    }

    /// Resource paths accepted by `filter`, in load order.
    pub fn find(&self, filter: impl Fn(&str) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        for p in &self.packages {
            for f in self.files(p) {
                if filter(f) {
                    out.push(format!("Packages/{}/{f}", p.name));
                }
            }
        }
        out
    }

    pub fn with_extension(&self, ext: &str) -> Vec<String> {
        self.find(|f| f.rsplit_once('.').is_some_and(|(_, e)| e == ext))
    }

    /// Resources whose file name is exactly `name`, in load order. This is how
    /// key maps, settings and menus of all packages are merged.
    pub fn named(&self, name: &str) -> Vec<String> {
        self.find(|f| f.rsplit('/').next() == Some(name))
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let (p, file) = self.split(path)?;
        if let Some(d) = &p.dir
            && p.dir_files.binary_search_by(|f| f.as_str().cmp(file)).is_ok()
            && let Ok(b) = std::fs::read(d.join(file))
        {
            return Some(b);
        }
        if let Some(b) = p.zip.as_ref().and_then(|z| z.read(file)) {
            return Some(b);
        }
        self.bundled.as_ref().filter(|_| p.bundled)?.read(&format!("{}/{file}", p.name))
    }

    pub fn read_text(&self, path: &str) -> Option<String> {
        self.read(path).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// Reads and parses a JSON resource; problems are reported, not fatal.
    pub fn read_json(&self, path: &str) -> Option<Value> {
        match crate::json::parse(&self.read_text(path)?) {
            Ok(v) => Some(v),
            Err(e) => {
                eprintln!("remex: {path}: {e}");
                None
            }
        }
    }
}
