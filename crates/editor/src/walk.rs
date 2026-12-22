//! Listing the files of folders, leaving out what is hidden or ignored.

use crate::sidebar::{Filters, Folder};
use std::path::{Path, PathBuf};

struct Rule {
    base: PathBuf,
    pattern: Vec<char>,
    negated: bool,
    dir_only: bool,
    /// Matches the path from `base`, not just the name.
    anchored: bool,
}

#[derive(Default)]
struct Ignore {
    rules: Vec<Rule>,
}

impl Ignore {
    fn read(&mut self, dir: &Path) {
        let Ok(text) = std::fs::read_to_string(dir.join(".gitignore")) else { return };
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (negated, line) = line.strip_prefix('!').map_or((false, line), |l| (true, l));
            let (dir_only, line) = line.strip_suffix('/').map_or((false, line), |l| (true, l));
            let anchored = line.contains('/');
            let pattern = line.trim_start_matches('/').chars().collect();
            self.rules.push(Rule { base: dir.to_owned(), pattern, negated, dir_only, anchored });
        }
    }

    fn hides(&self, path: &Path, is_dir: bool) -> bool {
        let name: Vec<char> = path.file_name().unwrap_or_default().to_string_lossy().chars().collect();
        let mut hidden = false;
        for r in self.rules.iter().filter(|r| is_dir || !r.dir_only) {
            let matches = if r.anchored {
                let rel: Vec<char> =
                    path.strip_prefix(&r.base).unwrap_or(path).to_string_lossy().chars().collect();
                git_glob(&r.pattern, &rel)
            } else {
                git_glob(&r.pattern, &name)
            };
            if matches {
                hidden = !r.negated;
            }
        }
        hidden
    }
}

/// `*` stops at slashes, `**` does not.
fn git_glob(p: &[char], t: &[char]) -> bool {
    match p {
        [] => t.is_empty(),
        ['*', '*', '/', rest @ ..] => {
            git_glob(rest, t) || (0..t.len()).any(|i| t[i] == '/' && git_glob(rest, &t[i + 1..]))
        }
        ['*', '*', rest @ ..] => (0..=t.len()).any(|i| git_glob(rest, &t[i..])),
        ['*', rest @ ..] => {
            let end = t.iter().position(|c| *c == '/').unwrap_or(t.len());
            (0..=end).any(|i| git_glob(rest, &t[i..]))
        }
        ['?', rest @ ..] => t.first().is_some_and(|c| *c != '/') && git_glob(rest, &t[1..]),
        ['[', rest @ ..] => {
            let Some(end) = rest.iter().skip(1).position(|c| *c == ']').map(|i| i + 1) else {
                return t.first() == Some(&'[') && git_glob(rest, &t[1..]);
            };
            let Some(&c) = t.first() else { return false };
            let (negated, set) = match rest[..end] {
                ['!' | '^', ref s @ ..] => (true, s),
                ref s => (false, s),
            };
            let mut hit = set.contains(&c);
            for w in set.windows(3).filter(|w| w[1] == '-') {
                hit |= w[0] <= c && c <= w[2];
            }
            hit != negated && git_glob(&rest[end + 1..], &t[1..])
        }
        ['\\', c, rest @ ..] => t.first() == Some(c) && git_glob(rest, &t[1..]),
        [c, rest @ ..] => t.first() == Some(c) && git_glob(rest, &t[1..]),
    }
}

/// Calls `f` with every file until it returns `false`.
pub fn walk(folders: &[Folder], filters: &Filters, gitignore: bool, f: &mut dyn FnMut(PathBuf) -> bool) {
    for folder in folders {
        let mut ignore = Ignore::default();
        if gitignore {
            // The folder may lie inside of a repository.
            let root = folder.path.ancestors().find(|d| d.join(".git").exists());
            if let Some(root) = root.filter(|r| *r != folder.path) {
                let mut dirs: Vec<&Path> =
                    folder.path.ancestors().skip(1).take_while(|d| d.starts_with(root)).collect();
                dirs.reverse();
                dirs.into_iter().for_each(|d| ignore.read(d));
            }
        }
        if !visit(folder, &folder.path, filters, gitignore, &mut ignore, 0, f) {
            return;
        }
    }
}

fn visit(
    folder: &Folder,
    dir: &Path,
    filters: &Filters,
    gitignore: bool,
    ignore: &mut Ignore,
    depth: usize,
    f: &mut dyn FnMut(PathBuf) -> bool,
) -> bool {
    let Ok(list) = std::fs::read_dir(dir) else { return true };
    let rules = ignore.rules.len();
    if gitignore {
        ignore.read(dir);
    }
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for e in list.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        let link = kind.is_symlink();
        let is_dir = kind.is_dir() || (link && folder.follow_symlinks && path.is_dir());
        if link && !folder.follow_symlinks && path.is_dir() {
            continue;
        }
        if filters.hides(folder, &path, is_dir)
            || ignore.hides(&path, is_dir)
            || (is_dir && e.file_name() == ".git")
        {
            continue;
        }
        if is_dir { dirs.push(path) } else { files.push(path) }
    }
    files.sort_unstable();
    dirs.sort_unstable();
    let mut go_on = files.into_iter().all(&mut *f);
    if depth < 64 {
        go_on = go_on && dirs.iter().all(|d| visit(folder, d, filters, gitignore, ignore, depth + 1, f));
    }
    ignore.rules.truncate(rules);
    go_on
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_patterns() {
        let m = |p: &str, t: &str| git_glob(&p.chars().collect::<Vec<_>>(), &t.chars().collect::<Vec<_>>());
        assert!(m("*.rs", "a.rs") && !m("*.rs", "a/b.rs"));
        assert!(m("a/**/b", "a/b") && m("a/**/b", "a/x/y/b") && m("**/x", "q/x"));
        assert!(m("[a-c]?", "bz") && !m("[!a-c]?", "bz") && m("a\\*", "a*"));
    }
}
