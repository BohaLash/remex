//! Installs packages: from lists, of which one comes with the source code of
//! the editor, from Git repositories, and from the disk. Each becomes an archive in
//! the folder `Native Packages`, which knows itself where it came from.
//!
//! Nothing here uses the network before the user asks for it.

pub mod link;
pub mod package;

use link::{Found, Link, Refs};
use package::{Installed, MAX_SIZE, Package, Source, title};
use remex_config::{CURL, Value, json, sha256};
use remex_editor::app::FileDialog;
use remex_editor::plugin::{Event, PluginHost};
use remex_editor::quick::{self, Item};
use remex_editor::{App, Effect, WindowId};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;

/// Where `.github/workflows/packages.yml` puts the list and its archives. Only
/// packages from here were reviewed, so others need the consent of the user.
pub const LIST: &str = "https://github.com/BohaLash/remex/releases/download/packages/";
pub const INDEX: &str = "index.json";

/// The addresses of all lists.
const SETTING: &str = "package_lists";

/// Downloads something, or tells why not.
pub type Get = Arc<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

/// A package together with where it came from.
type Origin = (Package, Source);

/// Downloads with the program for that.
pub fn download(address: &str) -> Result<Vec<u8>, String> {
    let problem = |e: std::io::Error| remex_config::not_started(CURL, &e);
    let mut child = Command::new(CURL)
        .args(["-gfsSL", "--proto", "=https", "--connect-timeout", "20"])
        // Gives up when nothing comes for a while, not after a fixed time.
        .args(["--speed-limit", "1", "--speed-time", "30", "--", address])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(problem)?;
    let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let mut bytes = Vec::new();
    let read = out.take(MAX_SIZE as u64 + 1).read_to_end(&mut bytes);
    if bytes.len() > MAX_SIZE || read.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        read.map_err(problem)?;
        return Err(package::too_large());
    }
    let mut text = String::new();
    let _ = err.take(4096).read_to_string(&mut text);
    match child.wait().map_err(problem)?.success() {
        true => Ok(bytes),
        false => Err(format!("{address}: {}", text.trim())),
    }
}

/// The address of a list without what is the same for all.
pub(crate) fn plain(list: &str) -> &str {
    list.trim_start_matches("https://").trim_end_matches('/')
}

/// The lists that the user wants, and which of them cannot be used.
fn wanted_lists(app: &App) -> (Vec<String>, Vec<String>) {
    let (mut lists, mut problems) = (vec![], vec![]);
    for text in app.prefs.global().strings(SETTING) {
        let address = text.trim();
        let address = address.strip_suffix(INDEX).unwrap_or(address).trim_end_matches('/');
        let bad = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '@' | '?' | '#');
        if plain(address).is_empty() || !address.starts_with("https://") || address.contains(bad) {
            problems.push(format!("“{text}” in the setting {SETTING} is not a plain address with https://."));
            continue;
        }
        let list = format!("{address}/");
        if !lists.contains(&list) {
            lists.push(list);
        }
    }
    (lists, problems)
}

/// A package in a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The address of the list.
    pub list: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// The version of the editor that it needs.
    pub needs: Option<String>,
    pub file: String,
    pub sum: String,
    /// The repository of a package that others made.
    pub repo: Option<String>,
}

/// Reads several lists at once, and tells which of them cannot be read.
fn read_lists(get: &Get, lists: &[String]) -> (Vec<Entry>, Vec<String>) {
    let results: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = lists.iter().map(|l| s.spawn(|| read_list(get, l))).collect();
        threads.into_iter().filter_map(|t| t.join().ok()).collect()
    });
    let (mut entries, mut problems) = (vec![], vec![]);
    for r in results {
        match r {
            Ok(e) => entries.extend(e),
            Err(e) => problems.push(e),
        }
    }
    (entries, problems)
}

fn read_list(get: &Get, list: &str) -> Result<Vec<Entry>, String> {
    let problem = |e: String| format!("The list of packages {} cannot be read. {e}", plain(list));
    let bytes = get(&format!("{list}{INDEX}")).map_err(problem)?;
    let all = json::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| problem(e.to_string()))?;
    let all = all.get("packages").and_then(Value::as_array);
    let all = all.ok_or_else(|| problem("It has no “packages”.".into()))?;
    let entry = |v: &Value| {
        let text = |k: &str| v.str(k).map(str::to_owned);
        Some(Entry {
            list: list.to_owned(),
            name: text("name")?,
            version: text("version")?,
            description: text("description").unwrap_or_default(),
            needs: text("remex"),
            file: text("file").filter(|f| !f.contains('/'))?,
            sum: text("sha256")?,
            repo: text("repo"),
        })
    };
    Ok(all.iter().filter_map(entry).collect())
}

fn get_listed(get: &Get, e: &Entry) -> Result<Origin, String> {
    package::check_version(&e.name, e.needs.as_deref())?;
    let archive = get(&format!("{}{}", e.list, e.file))?;
    if sha256::hex(&archive[..]).map_err(|e| e.to_string())? != e.sum {
        return Err(format!("The download of “{}” is damaged, or not what it should be.", title(&e.name)));
    }
    let package = Package::new(package::unpack(archive, "")?, &e.name)?;
    if package.name != e.name {
        return Err(format!("“{}” has another name in the list.", package.name));
    }
    Ok((package, Source::List { list: e.list.clone(), sum: e.sum.clone() }))
}

fn read_refs(get: &Get, repo: &str) -> Result<Refs, String> {
    let answer = get(&link::refs_address(repo)).map_err(|e| {
        // Servers do not tell whether something is private or not there.
        let missing = ["401", "403", "404"].iter().any(|n| e.contains(&format!("error: {n}")));
        if missing { format!("There is no public repository {repo}.") } else { e }
    })?;
    Refs::parse(&answer).ok_or_else(|| format!("There is no Git repository at {repo}."))
}

/// Finds the commit that a link stands for.
pub fn find(get: &Get, link: &Link) -> Result<Found, String> {
    read_refs(get, &link.repo)?.find(link.at.as_deref())
}

/// Gets a package from a repository.
pub fn get_commit(get: &Get, repo: &str, found: Found) -> Result<Origin, String> {
    let mut archive = Err("There is no archive of it.".to_owned());
    for address in link::archives(repo, &found.commit) {
        // Some servers answer with a page instead of an error.
        archive = get(&address).and_then(|a| match a.starts_with(b"PK") {
            true => Ok(a),
            false => Err(format!("{address} is not an archive.")),
        });
        if archive.is_ok() {
            break;
        }
    }
    let archive = archive?;
    let commit = match link::commit_of(&archive) {
        Some(c) if !c.starts_with(&found.commit) => {
            return Err(format!("{repo} answered with another commit than the one asked for."));
        }
        c => c.unwrap_or(found.commit),
    };
    let name = found.folder.rsplit('/').next().filter(|f| !f.is_empty());
    let name = name.or_else(|| repo.rsplit('/').next()).unwrap_or(repo);
    let package = Package::new(package::unpack(archive, &found.folder)?, name)?;
    let source = Source::Repo { repo: repo.to_owned(), follows: found.follows, folder: found.folder, commit };
    Ok((package, source))
}

/// A newer version of an installed package.
struct Update {
    old: Installed,
    /// What is different, for people.
    change: String,
    new: Newer,
}

enum Newer {
    Listed(Entry),
    Commit(String, Found),
}

impl Update {
    fn get(&self, get: &Get) -> Result<Origin, String> {
        let name = title(&self.old.name);
        let new = match &self.new {
            Newer::Listed(e) => get_listed(get, e),
            Newer::Commit(repo, found) => get_commit(get, repo, found.clone()),
        };
        let new = new.map_err(|e| format!("{name}: {e}"))?;
        match new.0.name == self.old.name {
            true => Ok(new),
            false => Err(format!("“{name}” is called “{}” now. Remove it and install it again.", new.0.name)),
        }
    }
}

/// The address of the list that a package came from.
fn list_of(p: &Installed) -> Option<&str> {
    match &p.source {
        Some(Source::List { list, .. }) => Some(list),
        _ => None,
    }
}

fn arrow(old: &str, new: &str) -> String {
    let named = |v: &str| if v.is_empty() { "?".to_owned() } else { v.to_owned() };
    if old == new { format!("{} changed", named(old)) } else { format!("{} → {}", named(old), named(new)) }
}

/// Finds newer versions, and what went wrong.
fn find_updates(get: &Get, all: Vec<Installed>) -> (Vec<Update>, Vec<String>) {
    let mut lists: Vec<String> = all.iter().filter_map(|p| list_of(p).map(str::to_owned)).collect();
    lists.sort();
    lists.dedup();
    let (entries, mut problems) = read_lists(get, &lists);
    let find = |old: Installed| -> Result<Option<Update>, String> {
        let (change, new) = match &old.source {
            // Another list may have a package with the same name.
            Some(Source::List { list, sum }) => {
                let new = entries.iter().find(|e| e.list == *list && e.name == old.name && e.sum != *sum);
                let fits = |e: &&Entry| package::check_version(&e.name, e.needs.as_deref()).is_ok();
                let Some(e) = new.filter(fits) else { return Ok(None) };
                (arrow(&old.version, &e.version), Newer::Listed(e.clone()))
            }
            Some(Source::Repo { repo, follows: Some(name), folder, commit }) => {
                let refs = read_refs(get, repo).map_err(|e| format!("{}: {e}", title(&old.name)))?;
                let gone = || format!("{}: there is no {name} in {repo} any more.", title(&old.name));
                let new = refs.commit(name).ok_or_else(gone)?;
                if new == commit {
                    return Ok(None);
                }
                let change = arrow(link::short(commit), link::short(new));
                let (commit, follows) = (new.to_owned(), Some(name.clone()));
                let found = Found { commit, follows, folder: folder.clone() };
                (change, Newer::Commit(repo.clone(), found))
            }
            _ => return Ok(None),
        };
        Ok(Some(Update { old, change, new }))
    };
    // Each may ask another server.
    let results: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = all.into_iter().map(|p| s.spawn(|| find(p))).collect();
        threads.into_iter().map(|t| t.join().unwrap_or(Ok(None))).collect()
    });
    let mut updates = vec![];
    for r in results {
        match r {
            Ok(u) => updates.extend(u),
            Err(e) => problems.push(e),
        }
    }
    (updates, problems)
}

/// The commands for packages.
pub struct Store {
    get: Get,
}

/// Adds the commands to the editor.
pub fn install(app: &mut App) {
    install_with(app, Arc::new(download));
}

/// The same with another way to download, for tests.
pub fn install_with(app: &mut App, get: Get) {
    app.plugins.hosts.push(Rc::new(Store { get }));
}

impl PluginHost for Store {
    fn run_window(&self, app: &mut App, window: Option<WindowId>, name: &str, args: &Value) -> bool {
        let command = match name {
            "packages_install" => install_listed,
            "packages_install_from_link" => install_link,
            "packages_install_from_disk" => install_disk,
            "packages_update" => update,
            "packages_remove" => remove,
            _ => return false,
        };
        if let Some(w) = window.or(app.active_window) {
            command(app, w, &self.get, args);
        }
        true
    }
}

/// Works in the background, and goes on with the result.
fn background<T: Send + 'static>(
    app: &App,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(&mut App, T) + Send + 'static,
) {
    let handle = app.handle();
    std::thread::spawn(move || {
        let result = work();
        handle.post(move |app| then(app, result));
    });
}

fn tell(app: &mut App, text: String) {
    app.effects.push(Effect::Ask(text, vec!["OK".into()], Box::new(|_, _| {})));
    app.redraw = true;
}

fn install_listed(app: &mut App, w: WindowId, get: &Get, _: &Value) {
    let (lists, mut problems) = wanted_lists(app);
    if lists.is_empty() && problems.is_empty() {
        return app.status(Some(w), &format!("The setting {SETTING} names no lists"));
    }
    app.status(Some(w), "Looking for packages…");
    let (work, get) = (get.clone(), get.clone());
    background(
        app,
        move || read_lists(&work, &lists),
        move |app, (list, more)| {
            problems.extend(more);
            if problems.is_empty() || !list.is_empty() {
                choose(app, w, get, list);
            } else {
                app.status(Some(w), "");
            }
            if !problems.is_empty() {
                tell(app, problems.join("\n\n"));
            }
        },
    );
}

fn choose(app: &mut App, w: WindowId, get: Get, mut list: Vec<Entry>) {
    let there = package::installed(&app.prefs.paths.native());
    let all = list.len();
    list.retain(|e| !there.iter().any(|p| p.name.eq_ignore_ascii_case(&e.name)));
    if list.is_empty() {
        let text = if all == 0 { "There are no packages yet" } else { "All packages are installed" };
        return app.status(Some(w), text);
    }
    let item = |e: &Entry| Item {
        details: {
            let list = (e.list != LIST).then(|| plain(&e.list));
            let about = [Some(&*e.description).filter(|d| !d.is_empty()), e.repo.as_deref(), list];
            about.into_iter().flatten().collect::<Vec<_>>().join("  –  ")
        },
        annotation: match package::check_version(&e.name, e.needs.as_deref()) {
            Ok(()) => e.version.clone(),
            Err(_) => format!("needs Remex {}", e.needs.as_deref().unwrap_or("")),
        },
        ..Item::new(title(&e.name))
    };
    let items = list.iter().map(item).collect();
    app.status(Some(w), "");
    let pick = move |app: &mut App, i: usize| {
        let entry = list.swap_remove(i);
        app.status(Some(w), &format!("Installing {}…", title(&entry.name)));
        let ask = entry.list != LIST;
        background(app, move || get_listed(&get, &entry), move |app, new| offer(app, w, new, ask));
    };
    quick::show(app, w, "Install a package", items, Box::new(pick));
}

fn install_link(app: &mut App, w: WindowId, get: &Get, args: &Value) {
    if let Some(text) = args.str("link") {
        return follow(app, w, get.clone(), text);
    }
    // Most people have copied it just before.
    let copied = app.platform.clipboard().unwrap_or_default();
    let is_link = copied.contains("://") || copied.starts_with("git@");
    let copied = if is_link && Link::parse(&copied).is_ok() { copied.trim() } else { "" };
    let get = get.clone();
    let caption = "Link to a repository, maybe with #branch or #commit";
    let enter = move |app: &mut App, text: String| {
        if !text.trim().is_empty() {
            follow(app, w, get, &text);
        }
    };
    quick::input(app, w, caption, copied, Box::new(enter), None);
}

fn follow(app: &mut App, w: WindowId, get: Get, text: &str) {
    let link = match Link::parse(text) {
        Ok(l) => l,
        Err(e) => return tell(app, e),
    };
    app.status(Some(w), &format!("Downloading {}…", link.name()));
    let work = move || get_commit(&get, &link.repo, find(&get, &link)?);
    background(app, work, move |app, new| offer(app, w, new, true));
}

fn install_disk(app: &mut App, w: WindowId, _: &Get, args: &Value) {
    let start = move |app: &mut App, path: PathBuf| {
        let work = move || Ok((package::read_disk(&path)?, Source::Disk(path)));
        background(app, work, move |app, new| offer(app, w, new, true));
    };
    if let Some(path) = args.str("path") {
        return start(app, PathBuf::from(path));
    }
    let dialog = FileDialog::Open { folders: true, files: true, multiple: false, directory: None };
    let done = move |app: &mut App, paths: Vec<PathBuf>| {
        if let Some(path) = paths.into_iter().next() {
            start(app, path);
        }
    };
    app.effects.push(Effect::Dialog(w, dialog, Box::new(done)));
}

/// Checks a package before it is installed. If nobody else has looked at it,
/// the user has to agree.
fn offer(app: &mut App, w: WindowId, new: Result<Origin, String>, ask: bool) {
    let (package, source) = match new {
        Ok(n) => n,
        Err(e) => return tell(app, e),
    };
    let name = title(&package.name);
    let same = |n: &str| n.eq_ignore_ascii_case(&package.name);
    let old = package::installed(&app.prefs.paths.native()).into_iter().find(|p| same(&p.name));
    // Files of both would be mixed.
    if old.is_none() && app.prefs.packages.names().any(same) {
        return tell(
            app,
            format!("There is another package “{name}” already. Remove it before you install this one."),
        );
    }
    if !ask {
        return keep(app, w, vec![(package, source)], vec![], "Installed");
    }
    let version = if package.version.is_empty() { String::new() } else { format!(" {}", package.version) };
    let mut text = format!("Install “{name}”{version}?\n\nIt comes from {}.", source.describe());
    if let Some(old) = old {
        let from = old.source.map_or(String::new(), |s| format!(" from {}", s.describe()));
        text.push_str(&format!(" It replaces the version{from}."));
    }
    text.push_str(
        "\n\nRemex has not checked it. A package can do whatever you can: read and change files, use the \
         network and start programs. Install only what you trust.",
    );
    let done = move |app: &mut App, choice: usize| {
        if choice == 0 {
            keep(app, w, vec![(package, source)], vec![], "Installed");
        }
    };
    app.status(Some(w), "");
    app.effects.push(Effect::Ask(text, vec!["Install".into(), "Cancel".into()], Box::new(done)));
    app.redraw = true;
}

/// Saves packages and starts to use them.
fn keep(app: &mut App, w: WindowId, new: Vec<Origin>, mut problems: Vec<String>, done: &'static str) {
    let folder = app.prefs.paths.native();
    let work = move || {
        let mut names = vec![];
        for (package, source) in &new {
            match package::save(&folder, package, source) {
                Ok(()) => names.push(title(&package.name).to_owned()),
                Err(e) => problems.push(e),
            }
        }
        (names, problems)
    };
    background(app, work, move |app, (names, problems)| {
        if !names.is_empty() {
            changed(app);
            app.status(Some(w), &format!("{done} {}", names.join(", ")));
        }
        if !problems.is_empty() {
            tell(app, problems.join("\n\n"));
        }
    });
}

fn changed(app: &mut App) {
    app.reload_packages();
    app.emit(Event::PackagesChanged);
}

fn update(app: &mut App, w: WindowId, get: &Get, _: &Value) {
    let all = package::installed(&app.prefs.paths.native());
    if all.is_empty() {
        return app.status(Some(w), "No packages are installed");
    }
    // Lists that the user does not want any more are not asked.
    let (lists, _) = wanted_lists(app);
    let (all, left): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|p| list_of(p).is_none_or(|l| lists.iter().any(|x| x == l)));
    let left: Vec<_> = left.iter().map(|p| title(&p.name)).collect();
    let nothing = match left.is_empty() {
        true => "All packages are up to date".to_owned(),
        false => format!("No updates. The lists of these are not in {SETTING}: {}", left.join(", ")),
    };
    app.status(Some(w), "Looking for newer versions…");
    let (work, get) = (get.clone(), get.clone());
    background(
        app,
        move || find_updates(&work, all),
        move |app, (updates, problems)| {
            if !problems.is_empty() {
                tell(app, problems.join("\n\n"));
            }
            match updates.is_empty() {
                true if problems.is_empty() => app.status(Some(w), &nothing),
                true => app.status(Some(w), ""),
                false => choose_updates(app, w, get, updates),
            }
        },
    );
}

fn choose_updates(app: &mut App, w: WindowId, get: Get, mut updates: Vec<Update>) {
    let all = usize::from(updates.len() > 1);
    let mut items = vec![];
    if all == 1 {
        let names: Vec<_> = updates.iter().map(|u| title(&u.old.name)).collect();
        items.push(Item { details: names.join(", "), ..Item::new("Update All") });
    }
    items.extend(updates.iter().map(|u| Item {
        details: u.old.source.as_ref().map_or(String::new(), Source::describe),
        annotation: u.change.clone(),
        ..Item::new(title(&u.old.name))
    }));
    app.status(Some(w), "");
    let pick = move |app: &mut App, i: usize| {
        if let Some(i) = i.checked_sub(all) {
            updates = vec![updates.swap_remove(i)];
        }
        app.status(Some(w), "Updating…");
        let work = move || {
            let (mut new, mut problems) = (vec![], vec![]);
            for u in updates {
                match u.get(&get) {
                    Ok(n) => new.push(n),
                    Err(e) => problems.push(e),
                }
            }
            (new, problems)
        };
        background(app, work, move |app, (new, problems)| keep(app, w, new, problems, "Updated"));
    };
    quick::show(app, w, "Update packages", items, Box::new(pick));
}

fn remove(app: &mut App, w: WindowId, _: &Get, _: &Value) {
    let mut all = package::installed(&app.prefs.paths.native());
    if all.is_empty() {
        return app.status(Some(w), "No packages are installed");
    }
    let item = |p: &Installed| Item {
        details: p.source.as_ref().map_or(String::new(), Source::describe),
        annotation: p.version.clone(),
        ..Item::new(title(&p.name))
    };
    let items = all.iter().map(item).collect();
    let pick = move |app: &mut App, i: usize| {
        let p = all.swap_remove(i);
        match std::fs::remove_file(&p.path) {
            Ok(()) => {
                changed(app);
                app.status(Some(w), &format!("Removed {}", title(&p.name)));
            }
            Err(e) => tell(app, format!("“{}” cannot be removed: {e}", title(&p.name))),
        }
    };
    quick::show(app, w, "Remove a package", items, Box::new(pick));
}
