//! What a package consists of, whatever it was made from.

use remex_config::zip::{self, Zip};
use remex_config::{Map, Value, json, map};
use std::path::{Path, PathBuf};

/// Describes a package, in its main folder.
pub const MANIFEST: &str = "remex.json";
/// Tells where a package came from. Only the editor writes it: files that begin
/// with a dot are left out of packages.
const SOURCE: &str = ".remex-source.json";

/// Neither an archive nor its files together may be larger.
pub const MAX_SIZE: usize = 64 << 20;
const MAX_FILES: usize = 20_000;

/// Kinds of files that the editor uses.
const USED: &[&str] = &["lua", "tmLanguage", "tmTheme", "tmPreferences", "tmSnippet"];

pub type Files = Vec<(String, Vec<u8>)>;

#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub description: String,
    pub files: Files,
}

/// Where a package came from, to find newer versions there.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// The address of a list, and the checksum there.
    List { list: String, sum: String },
    /// A repository, and the name of the branch or tag that it follows.
    Repo { repo: String, follows: Option<String>, folder: String, commit: String },
    /// A folder or an archive.
    Disk(PathBuf),
}

impl Source {
    fn to_value(&self) -> Value {
        match self {
            Source::List { list, sum } => map! { "list" => list.as_str(), "sha256" => sum.as_str() },
            Source::Repo { repo, follows, folder, commit } => map! {
                "repo" => repo.as_str(),
                "follows" => follows.as_deref().map(str::to_owned),
                "folder" => folder.as_str(),
                "commit" => commit.as_str(),
            },
            Source::Disk(path) => map! { "path" => path.display().to_string() },
        }
        .into()
    }

    fn from_value(v: &Value) -> Option<Source> {
        let text = |k: &str| v.str(k).map(str::to_owned);
        if let (Some(list), Some(sum)) = (text("list"), text("sha256")) {
            return Some(Source::List { list, sum });
        }
        if let (Some(repo), Some(commit)) = (text("repo"), text("commit")) {
            let folder = text("folder").unwrap_or_default();
            return Some(Source::Repo { repo, follows: text("follows"), folder, commit });
        }
        text("path").map(|p| Source::Disk(p.into()))
    }

    /// For people.
    pub fn describe(&self) -> String {
        match self {
            Source::List { list, .. } if list == crate::LIST => "the list of Remex".to_owned(),
            Source::List { list, .. } => format!("the list {}", crate::plain(list)),
            Source::Repo { repo, follows, folder, commit } => {
                let folder = if folder.is_empty() { String::new() } else { format!("/{folder}") };
                let name = follows.as_deref().unwrap_or("HEAD");
                let name = match (name.strip_prefix("refs/heads/"), name.strip_prefix("refs/tags/")) {
                    (Some(branch), _) => format!("branch {branch}, "),
                    (_, Some(tag)) => format!("tag {tag}, "),
                    _ => String::new(),
                };
                format!("{repo}{folder}, {name}commit {}", crate::link::short(commit))
            }
            Source::Disk(path) => path.display().to_string(),
        }
    }
}

/// How people see a name: those of official packages have `Remex` in front, so
/// that they differ from packages for Sublime Text.
pub fn title(name: &str) -> &str {
    name.strip_prefix(OFFICIAL).unwrap_or(name)
}

pub const OFFICIAL: &str = "Remex ";

/// It becomes the name of a file and part of the names of resources.
fn check_name(name: &str) -> Result<(), String> {
    let bad = |c: char| c.is_control() || matches!(c, '/' | '\\' | ':');
    let own = ["Default", "User"].iter().any(|n| n.eq_ignore_ascii_case(name));
    let blank = name.trim() != name || name.is_empty();
    if own || blank || name.len() > 100 || name.starts_with('.') || name.contains(bad) {
        return Err(format!("A package cannot have the name “{name}”."));
    }
    Ok(())
}

/// Is a version of the editor at least another one?
pub fn is_enough(version: &str, needed: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        let mut parts: Vec<u64> = v.trim().split('.').map(|p| p.parse().unwrap_or(0)).collect();
        parts.resize(4, 0);
        parts
    };
    parts(version) >= parts(needed)
}

pub fn check_version(name: &str, needed: Option<&str>) -> Result<(), String> {
    match needed.filter(|n| !is_enough(env!("CARGO_PKG_VERSION"), n)) {
        Some(n) => Err(format!("“{}” needs Remex {n} or later.", title(name))),
        None => Ok(()),
    }
}

/// Is it neither hidden nor made by a tool?
fn is_wanted(path: &str) -> bool {
    let bad = |c: &str| c.starts_with('.') || matches!(c, "__pycache__" | "__MACOSX" | "node_modules");
    !path.contains('\\') && !path.split('/').any(bad)
}

impl Package {
    /// Makes a package of files for this editor. `name` is used if it does not
    /// tell its own.
    pub fn new(files: Files, name: &str) -> Result<Package, String> {
        Package::read(files, name).and_then(|(p, needs)| check_version(&p.name, needs.as_deref()).map(|()| p))
    }

    /// Also takes a package for a later version, and tells which.
    pub fn read(files: Files, name: &str) -> Result<(Package, Option<String>), String> {
        let mut files: Files = files.into_iter().filter(|f| is_wanted(&f.0)).collect();
        files.sort();
        let manifest = files.iter().find(|f| f.0 == MANIFEST);
        let about = manifest.map(|f| json::parse(&String::from_utf8_lossy(&f.1)));
        let about = about.transpose().map_err(|e| format!("{MANIFEST}: {e}"))?.unwrap_or_default();
        let text = |k: &str| about.get(k).and_then(Value::to_text).unwrap_or_default();
        let name = about.str("name").unwrap_or(name).to_owned();
        check_name(&name)?;
        let end = |f: &str| f.rsplit_once('.').map_or("", |e| e.1).to_owned();
        let top = |kind: &str| files.iter().any(|f| !f.0.contains('/') && end(&f.0) == kind);
        if top("py") {
            if !top("lua") {
                return Err(format!(
                    "“{name}” has plugins in Python, which cannot be installed here. Use Package Control \
                     for it, or put it into the folder of packages."
                ));
            }
            // Made for both editors
            files.retain(|f| f.0.contains('/') || end(&f.0) != "py");
        }
        let used = |f: &str| USED.contains(&&*end(f)) || end(f).starts_with("sublime-");
        if about.is_null() && !files.iter().any(|f| used(&f.0)) {
            return Err(format!("“{name}” has nothing in it that Remex can use."));
        }
        let needs = about.str("remex").map(str::to_owned);
        Ok((Package { name, version: text("version"), description: text("description"), files }, needs))
    }

    /// The archive for the disk or for downloads. The same files always make
    /// the same archive.
    pub fn archive(&self, source: Option<&Source>) -> Vec<u8> {
        let source = source.map(|s| (SOURCE.to_owned(), json::to_string(&s.to_value()).into_bytes()));
        zip::write(&source.into_iter().chain(self.files.iter().cloned()).collect::<Files>())
    }
}

/// Reads an archive. Those of repositories have everything in one folder, which
/// is left out; `folder` is the part of the repository that is wanted.
pub fn unpack(archive: Vec<u8>, folder: &str) -> Result<Files, String> {
    let zip = Zip::from_memory(archive.into()).ok_or("It is not a zip archive.")?;
    let names: Vec<&str> = zip.names().filter(|n| !n.starts_with("__MACOSX/")).collect();
    let declared: usize = names.iter().filter_map(|n| zip.size(n)).sum();
    if declared > MAX_SIZE || names.len() > MAX_FILES {
        return Err(too_large());
    }
    let root = names.first().and_then(|n| n.split_once('/')).map(|n| format!("{}/", n.0));
    let root = root.filter(|r| names.iter().all(|n| n.starts_with(r))).unwrap_or_default();
    let start = if folder.is_empty() { root } else { format!("{root}{folder}/") };
    let mut files = Files::new();
    for name in names {
        let Some(short) = name.strip_prefix(&start).filter(|n| is_wanted(n)) else { continue };
        let body = zip.read(name).filter(|b| Some(b.len()) == zip.size(name));
        files.push((short.to_owned(), body.ok_or_else(|| format!("{name} in the archive is damaged."))?));
    }
    if files.is_empty() {
        return Err(match folder {
            "" => "The archive is empty.".to_owned(),
            f => format!("There is no folder “{f}” in it."),
        });
    }
    Ok(files)
}

pub fn too_large() -> String {
    format!("It is larger than {} MB, which is too much for a package.", MAX_SIZE >> 20)
}

/// Reads a folder.
pub fn read_folder(folder: &Path) -> Result<Files, String> {
    fn walk(folder: &Path, start: &str, size: &mut u64, out: &mut Files) -> Result<(), String> {
        let problem = |e: std::io::Error| format!("{}: {e}", folder.display());
        for e in std::fs::read_dir(folder).map_err(problem)? {
            let e = e.map_err(problem)?;
            let name = format!("{start}{}", e.file_name().to_string_lossy());
            // Follows links, which may lead in a circle.
            let Some(about) = std::fs::metadata(e.path()).ok().filter(|_| is_wanted(&name)) else { continue };
            if about.is_dir() && start.matches('/').count() < 16 {
                walk(&e.path(), &format!("{name}/"), size, out)?;
            } else if about.is_file() {
                *size += about.len();
                if *size > MAX_SIZE as u64 || out.len() >= MAX_FILES {
                    return Err(too_large());
                }
                let body = std::fs::read(e.path()).map_err(|p| format!("{}: {p}", e.path().display()))?;
                out.push((name, body));
            }
        }
        Ok(())
    }
    let mut files = Files::new();
    walk(folder, "", &mut 0, &mut files)?;
    Ok(files)
}

/// Reads a package from a folder or an archive on the disk.
pub fn read_disk(path: &Path) -> Result<Package, String> {
    let about = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let part = |p: Option<&std::ffi::OsStr>| p.map_or(String::new(), |p| p.to_string_lossy().into_owned());
    if about.is_dir() {
        return Package::new(read_folder(path)?, &part(path.file_name()));
    }
    if about.len() > MAX_SIZE as u64 {
        return Err(too_large());
    }
    let archive = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Package::new(unpack(archive, "")?, &part(path.file_stem()))
}

/// A package that is there already.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub description: String,
    pub source: Option<Source>,
    pub path: PathBuf,
}

/// Everything in the folder of installed packages, by name.
pub fn installed(folder: &Path) -> Vec<Installed> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut list: Vec<Installed> = entries
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().strip_suffix(".zip")?.to_owned();
            let zip = Zip::open(&e.path());
            let read = |file: &str| -> Map {
                let text = zip.as_ref().and_then(|z| z.read(file));
                let value = text.and_then(|t| json::parse(&String::from_utf8_lossy(&t)).ok());
                value.and_then(Value::into_object).unwrap_or_default()
            };
            let (about, source) = (Value::from(read(MANIFEST)), Value::from(read(SOURCE)));
            let text = |k: &str| about.get(k).and_then(Value::to_text).unwrap_or_default();
            let (version, description) = (text("version"), text("description"));
            let source = Source::from_value(&source);
            Some(Installed { name, version, description, source, path: e.path() })
        })
        .collect();
    list.sort_by_key(|p| title(&p.name).to_lowercase());
    list
}

/// Puts a package into the folder, in place of an earlier version.
pub fn save(folder: &Path, package: &Package, source: &Source) -> Result<(), String> {
    let name = &package.name;
    let result = (|| {
        std::fs::create_dir_all(folder)?;
        let new = folder.join(format!(".{name}.new"));
        std::fs::write(&new, package.archive(Some(source)))?;
        // The disk of a Mac does not tell letters of another case apart.
        for old in installed(folder).iter().filter(|p| p.name != *name && p.name.eq_ignore_ascii_case(name)) {
            std::fs::remove_file(&old.path)?;
        }
        std::fs::rename(&new, folder.join(format!("{name}.zip")))
    })();
    result.map_err(|e: std::io::Error| format!("“{name}” cannot be saved: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &str)]) -> Files {
        list.iter().map(|(n, b)| ((*n).to_owned(), b.as_bytes().to_vec())).collect()
    }

    fn names(p: &Package) -> Vec<&str> {
        p.files.iter().map(|f| f.0.as_str()).collect()
    }

    #[test]
    fn packages_describe_themselves() {
        let about = r#"{"name": "Tool", "version": "1.2", "description": "Does it", "remex": "0.1"}"#;
        let all = files(&[
            ("tool.lua", ""),
            ("remex.json", about),
            (".github/x.yml", ""),
            (".remex-source.json", "{}"),
            ("lib/node_modules/x.js", ""),
            ("lib/a.lua", ""),
        ]);
        let p = Package::new(all, "remex-tool").unwrap();
        assert_eq!((&*p.name, &*p.version, &*p.description), ("Tool", "1.2", "Does it"));
        assert_eq!(names(&p), ["lib/a.lua", "remex.json", "tool.lua"]);
        // Themes and the like need no description.
        let p = Package::new(files(&[("Dark.sublime-color-scheme", "{}")]), "dark-theme").unwrap();
        assert_eq!((&*p.name, &*p.version), ("dark-theme", ""));
    }

    #[test]
    fn refuses_what_is_no_package() {
        let no = |list: &[(&str, &str)], name: &str| Package::new(files(list), name).unwrap_err();
        assert!(no(&[("main.rs", "")], "x").contains("nothing"));
        assert!(no(&[("x.py", ""), ("x.sublime-keymap", "")], "x").contains("Python"));
        assert!(no(&[("remex.json", "{")], "x").contains("remex.json"));
        let later = [("remex.json", r#"{"remex": "99.0"}"#)];
        assert!(no(&later, "x").contains("Remex 99.0"));
        assert_eq!(Package::read(files(&later), "x").unwrap().1.unwrap(), "99.0");
        for name in ["", "User", "default", "a/b", "..", ".x", "a:b", " a", "a\nb"] {
            assert!(no(&[("x.lua", "")], name).contains("name"), "{name}");
        }
        // One for both editors is fine, without its part for the other.
        let both = Package::new(files(&[("x.py", ""), ("x.lua", ""), ("lib/y.py", "")]), "x").unwrap();
        assert_eq!(names(&both), ["lib/y.py", "x.lua"]);
    }

    #[test]
    fn versions_of_the_editor() {
        assert!(is_enough("0.2.0", "0.2"));
        assert!(is_enough("0.10.0", "0.9.5"));
        assert!(!is_enough("0.1.9", "0.2.0"));
    }

    #[test]
    fn unpacks_archives() {
        let repo = zip::write(&files(&[("r-1/a.lua", "1"), ("r-1/sub/dir/b.lua", "2"), ("r-1/.git/x", "")]));
        assert_eq!(unpack(repo.clone(), "").unwrap(), files(&[("a.lua", "1"), ("sub/dir/b.lua", "2")]));
        assert_eq!(unpack(repo.clone(), "sub/dir").unwrap(), files(&[("b.lua", "2")]));
        assert!(unpack(repo, "su").unwrap_err().contains("su"));
        let flat = zip::write(&files(&[("a.lua", "1"), ("sub/b.lua", "2"), ("__MACOSX/a", "")]));
        assert_eq!(unpack(flat, "").unwrap().len(), 2);
        assert!(unpack(b"<html>".to_vec(), "").is_err());
        // One that says that it unpacks to more than is allowed.
        let mut bomb = zip::write(&files(&[("a.lua", "1")]));
        let at = bomb.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        bomb[at + 24..at + 28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(unpack(bomb, "").unwrap_err().contains("larger"));
    }

    #[test]
    fn sources_are_kept() {
        let repo = |follows: Option<&str>| Source::Repo {
            repo: "github.com/a/b".into(),
            follows: follows.map(str::to_owned),
            folder: "x".into(),
            commit: "0123456789".into(),
        };
        let all = [
            Source::List { list: "https://a.org/b/".into(), sum: "ab".into() },
            repo(None),
            repo(Some("HEAD")),
            Source::Disk("/x y".into()),
        ];
        for s in all {
            assert_eq!(Source::from_value(&s.to_value()), Some(s));
        }
        assert_eq!(repo(Some("refs/tags/v1")).describe(), "github.com/a/b/x, tag v1, commit 0123456");
    }
}
