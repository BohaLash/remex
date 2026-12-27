//! Links to Git repositories, and what is behind them.
//!
//! No Git is needed: a server tells its branches and tags to anyone who asks
//! as Git does over HTTPS, and the usual platforms make archives of a commit.

use remex_config::percent_decode;

/// A link that somebody has pasted.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// The repository without `https://`, such as `github.com/someone/tool`.
    pub repo: String,
    /// A branch, tag or commit, maybe with a folder after it: only the server
    /// knows which part of `a/b/c` is a branch.
    pub at: Option<String>,
}

/// What a link stands for right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub commit: String,
    /// The full name of what may get newer commits.
    pub follows: Option<String>,
    /// The folder of the package, or nothing.
    pub folder: String,
}

fn is_commit(s: &str) -> bool {
    (7..=64).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn is_whole_commit(s: &str) -> bool {
    is_commit(s) && matches!(s.len(), 40 | 64)
}

/// The beginning of a commit, for people.
pub fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

impl Link {
    /// Reads the address of a repository, or of a branch, tag, folder or commit
    /// as the pages of the usual platforms have it. `#name` at the end also
    /// names a branch, tag or commit.
    pub fn parse(text: &str) -> Result<Link, String> {
        let text = text.trim();
        let bad = || format!("“{text}” is not a link to a repository.");
        let (address, wanted) = text.split_once('#').map_or((text, None), |(a, b)| (a, Some(b)));
        let address = address.split('?').next().unwrap_or("");
        // As `git clone` has it: `git@github.com:someone/tool.git`
        let ssh = address.strip_prefix("ssh://").unwrap_or(address).strip_prefix("git@");
        let address = match ssh {
            Some(a) => a.replacen(':', "/", 1),
            None => {
                let plain = address.strip_prefix("https://").or_else(|| address.strip_prefix("http://"));
                plain.unwrap_or(address).to_owned()
            }
        };
        let (host, path) = address.split_once('/').ok_or_else(bad)?;
        if host.contains('@') {
            return Err("Links with a name or password are not supported.".to_owned());
        }
        let host = host.to_ascii_lowercase();
        let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':');
        if !host.contains('.') || !host.bytes().all(allowed) {
            return Err(bad());
        }
        let parts: Vec<String> = path.split('/').filter(|p| !p.is_empty()).map(percent_decode).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        // Where the repository ends, and what its page is about.
        let gitlab = parts.iter().position(|p| *p == "-");
        let git = parts.iter().position(|p| p.ends_with(".git"));
        let end = match (gitlab, git) {
            (Some(i), _) => i,
            (_, Some(i)) => i + 1,
            // Groups of GitLab may contain others.
            _ if host.starts_with("gitlab.") => parts.len(),
            _ => parts.len().min(2),
        };
        let name = |p: &&str| {
            let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'~' | b'+');
            p.bytes().all(allowed) && !matches!(*p, "." | "..")
        };
        let (repo, rest) = parts.split_at(end);
        if repo.len() < if git.is_some() { 1 } else { 2 } || !repo.iter().all(name) {
            return Err(bad());
        }
        let rest = if gitlab.is_some() { &rest[1..] } else { rest };
        let page = match rest {
            [] => None,
            ["tree" | "commit" | "commits" | "branch", at @ ..]
            | ["src", "branch" | "tag" | "commit", at @ ..]
            | ["releases", "tag", at @ ..]
            | ["src", at @ ..]
            | ["tags", at @ ..]
                if !at.is_empty() =>
            {
                Some(at.join("/"))
            }
            _ => {
                return Err(format!(
                    "“{text}” leads to a page that is not a repository, branch, tag, folder or commit."
                ));
            }
        };
        let repo = repo.join("/");
        let wanted = wanted.map(|w| percent_decode(w.trim())).filter(|w| !w.is_empty());
        Ok(Link {
            repo: format!("{host}/{}", repo.strip_suffix(".git").unwrap_or(&repo)),
            at: wanted.or(page),
        })
    }

    /// The last part, which names a package that does not do so itself.
    pub fn name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap_or(&self.repo)
    }
}

/// Where a server lists its branches and tags.
pub fn refs_address(repo: &str) -> String {
    format!("https://{repo}.git/info/refs?service=git-upload-pack")
}

/// Where the archive of a commit may be. Servers of one's own run different
/// programs, so there may be more than one place to try.
pub fn archives(repo: &str, commit: &str) -> Vec<String> {
    let name = repo.rsplit('/').next().unwrap_or("");
    let host = repo.split('/').next().unwrap_or("");
    // GitHub, and also Codeberg, Forgejo and Gitea
    let usual = format!("https://{repo}/archive/{commit}.zip");
    let gitlab = format!("https://{repo}/-/archive/{commit}/{name}-{commit}.zip");
    match host {
        "github.com" | "codeberg.org" => vec![usual],
        "bitbucket.org" => vec![format!("https://{repo}/get/{commit}.zip")],
        h if h.starts_with("gitlab.") => vec![gitlab],
        _ => vec![usual, gitlab],
    }
}

/// The commit that an archive was made of: Git writes it to the end.
pub fn commit_of(archive: &[u8]) -> Option<String> {
    [40, 64].into_iter().find_map(|n| {
        let (rest, commit) = archive.split_at_checked(archive.len().checked_sub(n)?)?;
        let commit = std::str::from_utf8(commit).ok().filter(|c| is_whole_commit(c))?;
        rest.ends_with(&[n as u8, 0]).then(|| commit.to_owned())
    })
}

/// Branches and tags with their commits, by their full names.
pub struct Refs(Vec<(String, String)>);

impl Refs {
    /// Reads the answer of a server: lines that begin with their length, as
    /// four hexadecimal digits.
    pub fn parse(bytes: &[u8]) -> Option<Refs> {
        let (mut list, mut at, mut first) = (Vec::new(), 0, true);
        while let Some(digits) = bytes.get(at..at + 4) {
            let size = usize::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
            let line = bytes.get(at + 4..at + size.max(4))?;
            at += size.max(4);
            let line = String::from_utf8_lossy(line);
            if std::mem::take(&mut first) {
                if !line.starts_with("# service=git-upload-pack") {
                    return None;
                }
                continue;
            }
            // What the server can do follows after the first name.
            let line = line.split('\0').next().unwrap_or("").trim_end();
            let Some((commit, name)) = line.split_once(' ').filter(|l| is_whole_commit(l.0)) else {
                continue;
            };
            match name.strip_suffix("^{}") {
                // The commit of a tag that is an object of its own.
                Some(tag) => {
                    if let Some((_, known)) = list.last_mut().filter(|r: &&mut (String, String)| r.0 == tag) {
                        *known = commit.to_owned();
                    }
                }
                None if name == "HEAD"
                    || name.starts_with("refs/heads/")
                    || name.starts_with("refs/tags/") =>
                {
                    list.push((name.to_owned(), commit.to_owned()));
                }
                None => {}
            }
        }
        (!first).then_some(Refs(list))
    }

    pub fn commit(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|r| r.0 == name).map(|r| r.1.as_str())
    }

    /// Finds what a link stands for.
    pub fn find(&self, at: Option<&str>) -> Result<Found, String> {
        let Some(at) = at.map(|a| a.trim_matches('/')) else {
            let commit = self.commit("HEAD").ok_or("The repository is empty.")?.to_owned();
            return Ok(Found { commit, follows: Some("HEAD".to_owned()), folder: String::new() });
        };
        let after = |short: &str| {
            let rest = at.strip_prefix(short)?;
            if rest.is_empty() { Some("") } else { rest.strip_prefix('/') }
        };
        let named = (self.0.iter())
            .filter_map(|(name, commit)| {
                let short = name.strip_prefix("refs/heads/").or_else(|| name.strip_prefix("refs/tags/"));
                let short = short.unwrap_or(name);
                Some((short.len(), name.starts_with("refs/heads/"), name, commit, after(short)?))
            })
            .max_by_key(|r| (r.0, r.1));
        if let Some((.., name, commit, folder)) = named {
            let (commit, follows) = (commit.clone(), Some(name.clone()));
            return Ok(Found { commit, follows, folder: folder.to_owned() });
        }
        let (commit, folder) = at.split_once('/').unwrap_or((at, ""));
        let lower = commit.to_ascii_lowercase();
        if !is_commit(&lower) {
            return Err(format!("There is no branch, tag or commit “{at}” in the repository."));
        }
        let known = self.0.iter().map(|r| &r.1).find(|c| c.starts_with(&lower));
        let commit = known.cloned().unwrap_or(lower);
        Ok(Found { commit, follows: None, folder: folder.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links() {
        for (text, repo, at) in [
            ("https://github.com/a/b", "github.com/a/b", None),
            (" http://GitHub.com/a/b.git/ ", "github.com/a/b", None),
            ("github.com/a/b?tab=readme", "github.com/a/b", None),
            ("git@github.com:a/b.git", "github.com/a/b", None),
            ("ssh://git@github.com/a/b.git#dev", "github.com/a/b", Some("dev")),
            ("https://github.com/a/b/tree/feature/x", "github.com/a/b", Some("feature/x")),
            ("https://github.com/a/b/tree/main/My%20Tool", "github.com/a/b", Some("main/My Tool")),
            ("https://github.com/a/b/commit/0123abc", "github.com/a/b", Some("0123abc")),
            ("https://github.com/a/b/releases/tag/v1.0", "github.com/a/b", Some("v1.0")),
            ("https://github.com/a/b/tree/main#other", "github.com/a/b", Some("other")),
            ("https://gitlab.com/a/b/c", "gitlab.com/a/b/c", None),
            ("https://gitlab.com/a/b/c/-/tree/x/y?ref_type=heads", "gitlab.com/a/b/c", Some("x/y")),
            ("https://git.example.org/a/b/-/commit/0123abc", "git.example.org/a/b", Some("0123abc")),
            ("https://bitbucket.org/a/b/src/main/", "bitbucket.org/a/b", Some("main")),
            ("https://bitbucket.org/a/b/branch/x", "bitbucket.org/a/b", Some("x")),
            ("https://codeberg.org/a/b/src/branch/x/sub", "codeberg.org/a/b", Some("x/sub")),
            ("https://codeberg.org/a/b/src/tag/v1", "codeberg.org/a/b", Some("v1")),
            ("https://example.org:8443/pub/x/tool.git", "example.org:8443/pub/x/tool", None),
        ] {
            let link = Link { repo: repo.into(), at: at.map(str::to_owned) };
            assert_eq!(Link::parse(text), Ok(link), "{text}");
        }
        for text in [
            "",
            "tool",
            "https://github.com",
            "https://github.com/a",
            "https://github.com/a/b/pull/3",
            "https://github.com/a/b/issues",
            "https://name:secret@github.com/a/b",
            "https://github.com/a/b c",
            "https://github.com/../b",
            "file:///etc/passwd",
            "/home/me/tool",
        ] {
            assert!(Link::parse(text).is_err(), "{text}");
        }
    }

    fn refs() -> Refs {
        let mut answer = b"001e# service=git-upload-pack\n0000".to_vec();
        let lines = [
            format!("{} HEAD\0symref=HEAD:refs/heads/main agent=git\n", "1".repeat(40)),
            format!("{} refs/heads/a\n", "2".repeat(40)),
            format!("{} refs/heads/a/b\n", "3".repeat(40)),
            format!("{} refs/heads/main\n", "1".repeat(40)),
            format!("{} refs/pull/7/head\n", "4".repeat(40)),
            format!("{} refs/tags/a\n", "5".repeat(40)),
            format!("{} refs/tags/v1\n", "6".repeat(40)),
            format!("{} refs/tags/v1^{{}}\n", "7".repeat(40)),
        ];
        for l in lines {
            answer.extend(format!("{:04x}{l}", l.len() + 4).bytes());
        }
        answer.extend(b"0000");
        Refs::parse(&answer).unwrap()
    }

    #[test]
    fn finds_branches_tags_and_commits() {
        let refs = refs();
        let find = |at: &str| {
            let f = refs.find(Some(at)).unwrap();
            (f.commit[..1].to_owned(), f.follows.unwrap_or_default(), f.folder)
        };
        let is = |c: &str, name: &str, folder: &str| (c.to_owned(), name.to_owned(), folder.to_owned());
        assert_eq!(refs.find(None).unwrap().follows.as_deref(), Some("HEAD"));
        assert_eq!(find("a"), is("2", "refs/heads/a", ""));
        assert_eq!(find("a/b/c/d"), is("3", "refs/heads/a/b", "c/d"));
        assert_eq!(find("a/bc"), is("2", "refs/heads/a", "bc"));
        // Not the object of the tag, but its commit.
        assert_eq!(find("v1"), is("7", "refs/tags/v1", ""));
        assert_eq!(find("3333333/x"), is("3", "", "x"));
        assert_eq!(refs.find(Some("3333333")).unwrap().commit.len(), 40);
        assert_eq!(refs.find(Some("ABCDEF1")).unwrap().commit, "abcdef1");
        assert!(refs.find(Some("nothing")).is_err());
        // Pull requests are not part of the repository.
        assert!(refs.commit("refs/pull/7/head").is_none());
    }

    #[test]
    fn answers_that_are_not_from_git() {
        assert!(Refs::parse(b"").is_none());
        assert!(Refs::parse(b"<!DOCTYPE html>").is_none());
        assert!(Refs::parse(b"0008abcd").is_none());
        assert!(Refs::parse(b"001e# service=git-upload-pack\nffff").is_none());
        assert!(Refs::parse("00é".as_bytes()).is_none());
        assert!(Refs::parse(b"001e# service=git-upload-pack\n0000").unwrap().find(None).is_err());
    }

    #[test]
    fn archives_name_their_commit() {
        let commit = "0123456789abcdef".repeat(3)[..40].to_owned();
        let mut zip = remex_config::zip::write(&[("a".into(), vec![1])]);
        assert_eq!(commit_of(&zip), None);
        zip.truncate(zip.len() - 2);
        zip.extend([40, 0]);
        zip.extend(commit.bytes());
        assert_eq!(commit_of(&zip), Some(commit));
        assert!(remex_config::zip::Zip::from_memory(zip.into()).unwrap().contains("a"));
    }
}
