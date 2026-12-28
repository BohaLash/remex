//! Makes what the editor downloads: an archive of each package in
//! `packages/native` and `packages/external.json`, and the list of them.
//!
//! `publish FOLDER` puts them into a new folder. It stops at the first package
//! that has something wrong with it. No code of a package runs.

use remex_config::{Map, Value, json, map, sha256};
use remex_store::link::{Found, Link, is_whole_commit, short};
use remex_store::package::{MANIFEST, OFFICIAL, Package, read_folder};
use remex_store::{Get, INDEX, download, get_commit};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages")
}

fn folders(path: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut list: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    list.sort();
    Ok(list)
}

fn name_of(folder: &Path) -> String {
    folder.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// What every package in the list has to tell.
fn check(p: &Package) -> Result<&Package, String> {
    if !p.files.iter().any(|f| f.0 == MANIFEST) || p.version.is_empty() || p.description.is_empty() {
        return Err(format!("{MANIFEST} needs a name, a version and a description"));
    }
    Ok(p)
}

/// Is a commit part of a branch or tag? GitHub also gives those out that are
/// only in a copy of somebody else, as if they were of the repository itself.
fn is_in_history(repo: &str, commit: &str, folder: &Path) -> Result<bool, String> {
    let git = |args: &[&str]| {
        let mut c = Command::new("git");
        c.args(args).env("GIT_TERMINAL_PROMPT", "0").env("GIT_NO_LAZY_FETCH", "1").stderr(Stdio::null());
        c.output().map_err(|e| format!("git: {e}"))
    };
    let copy = folder.join("history");
    let _ = std::fs::remove_dir_all(&copy);
    let (address, to) = (format!("https://{repo}.git"), copy.to_string_lossy().into_owned());
    // All commits, without the files.
    if !git(&["clone", "-q", "--bare", "--filter=tree:0", "--", &address, &to])?.status.success() {
        return Err("the repository cannot be read".to_owned());
    }
    let names = git(&["-C", &to, "for-each-ref", "--contains", commit, "refs/heads", "refs/tags"])?;
    let _ = std::fs::remove_dir_all(&copy);
    Ok(names.status.success() && !names.stdout.is_empty())
}

fn external(get: &Get, v: &Value, folder: &Path) -> Result<(Package, String), String> {
    let text = |k: &str| v.str(k).ok_or_else(|| format!("it has no “{k}”"));
    let link = Link::parse(text("repo")?)?;
    let (name, version, commit) = (text("name")?, text("version")?, text("commit")?.to_owned());
    if link.at.is_some() || !is_whole_commit(&commit) {
        return Err("“repo” has to be a plain link, and “commit” a whole commit".to_owned());
    }
    if name.starts_with(OFFICIAL) {
        return Err(format!("only packages in this repository may begin with “{OFFICIAL}”"));
    }
    if !is_in_history(&link.repo, &commit, folder)? {
        return Err(format!("no branch or tag of {} has the commit {}", link.repo, short(&commit)));
    }
    let subfolder = v.str("folder").unwrap_or("").trim_matches('/').to_owned();
    let (package, _) = get_commit(get, &link.repo, Found { commit, follows: None, folder: subfolder })?;
    if package.name != name || package.version != version {
        return Err(format!("it calls itself “{}” {} there", package.name, package.version));
    }
    check(&package)?;
    Ok((package, link.repo))
}

fn publish(folder: &Path) -> Result<(), String> {
    let save = |name: &str, bytes: &[u8]| {
        let path = folder.join(name);
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))
    };
    std::fs::create_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut taken: Vec<String> = Vec::new();
    for part in ["vendor", "core"] {
        taken.extend(folders(&root().join(part))?.iter().map(|p| name_of(p).to_lowercase()));
    }
    let mut packages = vec![];
    for path in folders(&root().join("native"))? {
        let name = name_of(&path);
        // It may use what comes with the next version of the editor, which older
        // ones see in the list.
        let package = read_folder(&path).and_then(|f| Package::read(f, &name)).map(|(p, _)| p);
        let package = package.and_then(|p| check(&p).cloned()).map_err(|e| format!("{name}: {e}"))?;
        if package.name != name || !name.starts_with(OFFICIAL) {
            return Err(format!(
                "{name}: the folder needs the name of the package, with “{OFFICIAL}” in front"
            ));
        }
        packages.push((package, None));
    }
    let text = std::fs::read_to_string(root().join("external.json")).map_err(|e| e.to_string())?;
    let list = json::parse(&text).map_err(|e| format!("external.json: {e}"))?;
    let get: Get = Arc::new(download);
    for v in list.as_array().ok_or("external.json is not a list")? {
        let (package, repo) = external(&get, v, folder)
            .map_err(|e| format!("{}: {e}", v.str("name").unwrap_or("external.json")))?;
        packages.push((package, Some(repo)));
    }
    let mut entries = vec![];
    for (p, repo) in &packages {
        if taken.contains(&p.name.to_lowercase()) {
            return Err(format!("{}: there is another package with this name", p.name));
        }
        taken.push(p.name.to_lowercase());
        let archive = p.archive(None);
        let sum = sha256::hex(&archive[..]).map_err(|e| e.to_string())?;
        // GitHub changes other letters in the names of files. With the sum in
        // it a name always stands for the same content.
        let plain = |c: char| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '-' };
        let file: String = format!("{}-{}-{}.zip", p.name, p.version, &sum[..8]).chars().map(plain).collect();
        save(&file, &archive)?;
        println!("{} {}: {file}, {} bytes", p.name, p.version, archive.len());
        let about = p.files.iter().find(|f| f.0 == MANIFEST).expect("was checked");
        let about = json::parse(&String::from_utf8_lossy(&about.1)).map_err(|e| e.to_string())?;
        let mut entry: Map = map! {
            "name" => p.name.as_str(),
            "version" => p.version.as_str(),
            "description" => p.description.as_str(),
            "file" => file,
            "sha256" => sum,
        };
        if let Some(needs) = about.str("remex") {
            entry.insert("remex", needs);
        }
        if let Some(repo) = repo {
            entry.insert("repo", repo.as_str());
        }
        entries.push(Value::from(entry));
    }
    println!("{} packages", entries.len());
    save(INDEX, json::to_string_pretty(&map! { "packages" => entries }.into()).as_bytes())
}

fn main() -> ExitCode {
    let Some(folder) = std::env::args_os().nth(1) else {
        eprintln!("usage: publish FOLDER");
        return ExitCode::from(2);
    };
    match publish(Path::new(&folder)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
