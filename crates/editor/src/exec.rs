//! Build systems and the results they print.

use crate::app::App;
use crate::environment;
use crate::region::Region;
use crate::view::ViewId;
use crate::window::WindowId;
use remex_config::{Map, Value};
use remex_regex::{Captures, Regex, Scratch};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

#[derive(Default)]
pub struct BuildState {
    /// Process groups of running builds.
    pub running: Vec<(WindowId, i32)>,
    /// Stops the current search in files.
    pub search: Option<Arc<AtomicBool>>,
    /// Counts builds, so output of an old one can be told apart.
    generation: u64,
}

#[derive(Clone, Debug)]
pub struct BuildSystem {
    pub path: String,
    pub name: String,
    pub data: Map,
}

/// Variables that build files and projects may use.
pub fn variables(app: &App, w: WindowId) -> Vec<(String, String)> {
    let Some(window) = app.window(w) else { return vec![] };
    let mut out = vec![
        ("packages".into(), app.prefs.paths.packages().display().to_string()),
        ("platform".into(), crate::keymap::platform_name().to_owned()),
    ];
    let mut add = |prefix: &str, path: &Path| {
        let name = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
        out.push((prefix.to_owned(), path.display().to_string()));
        out.push((
            format!("{prefix}_path"),
            path.parent().map_or(String::new(), |p| p.display().to_string()),
        ));
        out.push((format!("{prefix}_name"), name(path.file_name())));
        out.push((format!("{prefix}_base_name"), name(path.file_stem())));
        out.push((format!("{prefix}_extension"), name(path.extension())));
    };
    if let Some(f) = window.active_view().and_then(|v| app.buffer(v).file.clone()) {
        add("file", &f);
    }
    if let Some(p) = &window.project_file {
        add("project", p);
    }
    if let Some(f) = window.side_bar.folders.first() {
        out.push(("folder".into(), f.path.display().to_string()));
    }
    out
}

/// Replaces `$name`, `${name}`, `${name:default}` and `${name/re/with/}`.
pub fn expand_text(text: &str, vars: &[(String, String)]) -> String {
    let get = |k: &str| vars.iter().find(|v| v.0 == k).map(|v| v.1.clone());
    crate::snippet::expand(text, "", "\t", &get).text
}

pub fn expand_vars(v: &Value, vars: &[(String, String)]) -> Value {
    match v {
        Value::Str(s) => expand_text(s, vars).into(),
        Value::Array(a) => Value::Array(a.iter().map(|v| expand_vars(v, vars)).collect()),
        Value::Object(m) => {
            Value::Object(Map(m.iter().map(|(k, v)| (k.to_owned(), expand_vars(v, vars))).collect()))
        }
        v => v.clone(),
    }
}

/// All build systems: those of packages and those of the project.
pub fn systems(app: &App, w: WindowId) -> Vec<BuildSystem> {
    let mut out: Vec<BuildSystem> = (app.prefs.packages.with_extension("sublime-build").into_iter())
        .filter_map(|path| {
            let data = app.prefs.packages.read_json(&path)?.into_object()?;
            let name = path.rsplit('/').next()?.trim_end_matches(".sublime-build").to_owned();
            Some(BuildSystem { path, name, data })
        })
        .collect();
    let project =
        app.window(w).and_then(|w| w.project.as_ref()?.get("build_systems")).map_or(&[][..], Value::items);
    for s in project.iter().filter_map(Value::as_object) {
        let name = s.get("name").and_then(Value::as_str).unwrap_or("Project").to_owned();
        out.push(BuildSystem { path: format!("project:{name}"), name, data: s.clone() });
    }
    out
}

/// Merges options meant for this platform.
fn for_platform(mut m: Map) -> Map {
    let key = match std::env::consts::OS {
        "macos" => "osx",
        other => other,
    };
    if let Some(Value::Object(own)) = m.get(key).cloned() {
        m.extend(own);
    }
    for k in ["osx", "windows", "linux"] {
        m.remove(k);
    }
    m
}

fn fits(app: &mut App, w: WindowId, s: &Map) -> bool {
    let Some(v) = app.window(w).and_then(|w| w.active_view()) else { return false };
    if let Some(sel) = s.get("selector").and_then(Value::as_str) {
        let scopes = app.buffer_mut(v).scope_at(0);
        if remex_syntax::Selector::new(sel).matches(scopes) {
            return true;
        }
    }
    let dir = app.buffer(v).file.as_ref().and_then(|f| f.parent()).map(Path::to_owned);
    let Some(files) = s.get("keyfiles").or(s.get("keyfile")) else { return false };
    let names: Vec<&str> =
        files.as_str().into_iter().chain(files.items().iter().filter_map(Value::as_str)).collect();
    let folders =
        app.window(w).map_or(vec![], |w| w.side_bar.folders.iter().map(|f| f.path.clone()).collect());
    dir.into_iter().chain(folders).any(|d| names.iter().any(|n| d.join(n).exists()))
}

/// Build systems that apply to the active file, with their variants.
pub fn choices(app: &mut App, w: WindowId) -> Vec<(BuildSystem, Option<String>)> {
    let chosen = app.window(w).map_or(String::new(), |w| w.build_system.clone());
    let all = systems(app, w);
    let mut out = Vec::new();
    for s in all {
        let take = if chosen.is_empty() {
            s.path.starts_with("project:") || fits(app, w, &s.data)
        } else {
            s.path == chosen
        };
        if !take {
            continue;
        }
        let variants = s.data.get("variants").map_or(vec![], |v| v.items().to_vec());
        out.push((s.clone(), None));
        out.extend(variants.iter().filter_map(|v| Some((s.clone(), Some(v.str("name")?.to_owned())))));
    }
    out
}

pub fn build(app: &mut App, w: WindowId, args: &Value) {
    let choices = choices(app, w);
    if choices.is_empty() {
        return app.status(Some(w), "No build system for this file");
    }
    if args.bool("select").unwrap_or(false) {
        let items = choices.iter().map(|(s, v)| match v {
            Some(v) => format!("{} – {v}", s.name),
            None => s.name.clone(),
        });
        let items = items.map(crate::quick::Item::new).collect();
        crate::quick::show(
            app,
            w,
            "Build with",
            items,
            Box::new(move |app, i| {
                let (s, v) = choices[i].clone();
                if let Some(window) = app.window_mut(w) {
                    (window.build_system, window.build_variant) = (s.path.clone(), v.clone());
                }
                start(app, w, &s, v.as_deref());
            }),
        );
        return;
    }
    let want = args.str("variant").map(str::to_owned).or_else(|| app.window(w)?.build_variant.clone());
    let (s, v) = choices.iter().find(|c| c.1 == want).unwrap_or(&choices[0]).clone();
    start(app, w, &s, v.as_deref());
}

fn start(app: &mut App, w: WindowId, s: &BuildSystem, variant: Option<&str>) {
    let mut data = for_platform(s.data.clone());
    let variants = data.remove("variants");
    if let Some(v) = variant {
        let found = variants.as_ref().map_or(&[][..], Value::items).iter().find(|x| x.str("name") == Some(v));
        if let Some(Value::Object(v)) = found {
            data.extend(for_platform(v.clone()));
        }
    }
    if app.prefs.global().bool("save_all_on_build", true) {
        let tabs: Vec<ViewId> = app.window(w).map_or(vec![], |w| w.tabs().collect());
        for v in tabs {
            if app.buffer(v).is_dirty() && app.buffer(v).file.is_some() {
                app.save(v);
            }
        }
    }
    let vars = variables(app, w);
    let mut args = match expand_vars(&Value::Object(data), &vars) {
        Value::Object(m) => m,
        _ => return,
    };
    for k in ["selector", "keyfiles", "name", "file_patterns", "cancel"] {
        args.remove(k);
    }
    if !args.contains_key("working_dir")
        && let Some(dir) = vars.iter().find(|v| v.0 == "file_path" || v.0 == "folder")
    {
        args.insert("working_dir", dir.1.as_str());
    }
    let target = args.remove("target").and_then(|t| t.as_str().map(str::to_owned)).unwrap_or("exec".into());
    app.run_in(Some(w), None, &target, &Value::Object(args));
}

/// The `exec` command: runs a program and shows its output.
pub fn exec(app: &mut App, w: WindowId, args: &Value) {
    if args.bool("kill").unwrap_or(false) {
        return cancel(app, w);
    }
    cancel(app, w);
    let v = app.widget(w, "output.exec");
    app.set_text(v, "");
    let quiet = args.bool("quiet").unwrap_or(false);
    for (key, setting) in [
        ("file_regex", "result_file_regex"),
        ("line_regex", "result_line_regex"),
        ("working_dir", "result_base_dir"),
        ("word_wrap", "word_wrap"),
    ] {
        if let Some(x) = args.get(key) {
            app.view_mut(v).settings.set(setting, x.clone());
        }
    }
    app.view_mut(v).scroll = (0.0, 0.0);
    if let Some(s) = args.str("syntax") {
        app.set_syntax(v, s);
    }
    app.buffer_mut(v).read_only = true;
    if let Some(window) = app.window_mut(w) {
        window.results_view = Some(v);
        window.panel = Some("output.exec".into());
        window.focus = crate::window::Focus::Tabs;
    }
    let shell = args.str("shell_cmd").map(str::to_owned);
    let words: Vec<String> = match args.get("cmd") {
        Some(Value::Str(s)) => vec![s.clone()],
        Some(v) => v.items().iter().filter_map(Value::to_text).collect(),
        None => vec![],
    };
    let mut command = match (&shell, words.split_first()) {
        (Some(s), _) => {
            // A login shell, so that PATH is what users expect.
            let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
            let mut c = Command::new(sh);
            c.args(["-l", "-c", s]);
            c
        }
        (None, Some((program, rest))) => {
            let mut c = Command::new(program);
            c.args(rest);
            c
        }
        _ => return app.status(Some(w), "The build system has no command"),
    };
    environment::load(app);
    environment::give(&mut command);
    if let Some(dir) = args.str("working_dir").filter(|d| Path::new(d).is_dir()) {
        command.current_dir(dir);
    }
    if let Some(p) = args.str("path") {
        command.env("PATH", p.replace("$PATH", &environment::var("PATH")));
    }
    for (k, x) in args.get("env").and_then(Value::as_object).iter().flat_map(|m| m.iter()) {
        let text = x.to_text().unwrap_or_default();
        let old = environment::var(k);
        command.env(k, text.replace(&format!("${k}"), &old));
    }
    let about = describe(&command, shell.as_deref(), &words);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => return print(app, v, &format!("{e}\n{about}\n[Finished]")),
    };
    let pid = child.id() as i32;
    app.build.running.push((w, pid));
    app.build.generation += 1;
    let generation = app.build.generation;
    app.status(Some(w), "Building");
    let handle = app.handle();
    let begin = Instant::now();
    let readers = [
        child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>),
        child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>),
    ];
    std::thread::spawn(move || {
        std::thread::scope(|s| {
            for mut r in readers.into_iter().flatten() {
                let handle = handle.clone();
                s.spawn(move || {
                    let mut buf = vec![0; 64 * 1024];
                    let mut rest = Vec::new();
                    while let Ok(n) = r.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        rest.extend_from_slice(&buf[..n]);
                        // Keep a character that is not complete yet.
                        let whole = match std::str::from_utf8(&rest) {
                            Err(e) if e.error_len().is_none() => e.valid_up_to(),
                            _ => rest.len(),
                        };
                        let text =
                            String::from_utf8_lossy(&rest[..whole]).replace("\r\n", "\n").replace('\r', "\n");
                        rest.drain(..whole);
                        handle.post(move |app| {
                            if app.build.generation == generation && app.views.contains_key(&v) {
                                print(app, v, &text);
                            }
                        });
                    }
                });
            }
        });
        let status = child.wait();
        let time = match begin.elapsed() {
            t if t.as_secs() < 1 => format!("{}ms", t.as_millis()),
            t => format!("{:.1}s", t.as_secs_f32()),
        };
        handle.post(move |app| {
            app.build.running.retain(|r| r.1 != pid);
            if app.build.generation != generation || !app.views.contains_key(&v) {
                return;
            }
            let ok = status.as_ref().is_ok_and(|s| s.success());
            let code = status.ok().and_then(|s| s.code());
            let end = match code {
                Some(0) => format!("[Finished in {time}]"),
                Some(c) => format!("[Finished in {time} with exit code {c}]\n{about}"),
                None => "[Cancelled]".into(),
            };
            if !quiet {
                print(app, v, &end);
            }
            let errors = results(app, v).len();
            app.status(
                Some(w),
                &match (ok, errors) {
                    (_, n) if n > 0 => {
                        format!("Build finished with {n} error{}", if n == 1 { "" } else { "s" })
                    }
                    (true, _) => "Build finished".into(),
                    _ if code.is_none() => "Build cancelled".into(),
                    _ => "Build failed".into(),
                },
            );
        });
    });
}

/// What ran, where, and where it looks for programs. Shown when it fails.
fn describe(command: &Command, shell: Option<&str>, words: &[String]) -> String {
    let what = shell.map_or_else(|| format!("[cmd: {words:?}]"), |s| format!("[shell_cmd: {s}]"));
    let dir = command.get_current_dir().map(Path::to_owned).or_else(|| std::env::current_dir().ok());
    let dir = dir.unwrap_or_default();
    let own = command.get_envs().find(|(k, _)| *k == "PATH").and_then(|(_, v)| v);
    let path = own.map_or_else(|| environment::var("PATH"), |p| p.to_string_lossy().into_owned());
    format!("{what}\n[dir: {}]\n[path: {path}]", dir.display())
}

fn print(app: &mut App, v: ViewId, text: &str) {
    let mut args = Map::new();
    args.insert("characters", text);
    args.insert("force", true);
    args.insert("scroll_to_end", true);
    app.run_text(v, "append", &Value::Object(args));
}

pub fn cancel(app: &mut App, w: WindowId) {
    for (_, pid) in app.build.running.iter().filter(|r| r.0 == w) {
        // SAFETY: signals the process group this editor created.
        unsafe { libc::kill(-pid, libc::SIGTERM) };
    }
    app.build.running.retain(|r| r.0 != w);
    if let Some(s) = &app.build.search {
        s.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildResult {
    pub at: Region,
    pub file: PathBuf,
    pub line: usize,
    /// None is 0.
    pub column: usize,
    pub message: String,
}

/// Places in files that the output of a build or a search refers to.
pub fn results(app: &App, v: ViewId) -> Vec<BuildResult> {
    let view = app.view(v);
    let get = |k: &str| view.settings.str(k).filter(|s| !s.is_empty()).and_then(|s| Regex::new(s).ok());
    let (file_re, line_re) = (get("result_file_regex"), get("result_line_regex"));
    let base = view.settings.str("result_base_dir").map(PathBuf::from).unwrap_or_default();
    let rope = &app.buffer(v).rope;
    let text = rope.text_lossless(0..rope.len());
    let (mut scratch, mut caps) = (Scratch::default(), Captures::default());
    let (mut out, mut at, mut file) = (Vec::new(), 0, None::<PathBuf>);
    for line in text.split_inclusive('\n') {
        // The command of a failed build may contain what looks like a place.
        let body = if line.starts_with("[shell_cmd: ") { "" } else { line.trim_end_matches('\n') };
        let mut group = |re: &Option<Regex>| -> Option<Vec<Option<String>>> {
            let re = re.as_ref()?;
            re.find_at(body.as_bytes(), 0, &mut scratch, &mut caps)
                .then(|| (0..caps.len()).map(|i| caps.get(i).map(|r| body[r].to_owned())).collect())
        };
        let num = |g: &[Option<String>], i: usize| g.get(i).and_then(|t| t.as_ref()?.parse::<usize>().ok());
        let region = Region::new(at, at + body.len());
        if let Some(g) = group(&file_re) {
            let path = base.join(g.get(1).cloned().flatten().unwrap_or_default());
            if line_re.is_none() {
                out.push(BuildResult {
                    at: region,
                    file: path,
                    line: num(&g, 2).unwrap_or(1),
                    column: num(&g, 3).unwrap_or(0),
                    message: g.get(4).cloned().flatten().unwrap_or_default(),
                });
            } else {
                file = Some(path);
            }
        } else if let (Some(g), Some(f)) = (group(&line_re), &file) {
            out.push(BuildResult {
                at: region,
                file: f.clone(),
                line: num(&g, 1).unwrap_or(1),
                column: num(&g, 2).unwrap_or(0),
                message: g.get(3).cloned().flatten().unwrap_or_default(),
            });
        }
        at += line.len();
    }
    out
}

/// Goes to the next or previous place in the output shown last.
pub fn go_result(app: &mut App, w: WindowId, forward: bool) {
    let Some(v) = app.window(w).and_then(|w| w.results_view).filter(|v| app.views.contains_key(v)) else {
        return;
    };
    let results = results(app, v);
    if results.is_empty() {
        return app.status(Some(w), "No results");
    }
    let at = app.view(v).selection.first();
    // Only one that was gone to is selected.
    let now = results.iter().position(|r| (r.at.begin(), r.at.end()) == (at.begin(), at.end()));
    let next = match (now, forward) {
        // A caret at the end of the output is not at a result.
        (Some(i), true) => (i + 1) % results.len(),
        (Some(i), false) => (i + results.len() - 1) % results.len(),
        (None, true) => results.iter().position(|r| r.at.begin() >= at.b).unwrap_or(0),
        (None, false) => results.iter().rposition(|r| r.at.end() < at.b).unwrap_or(results.len() - 1),
    };
    go_to(app, w, v, &results[next]);
}

pub fn go_to(app: &mut App, w: WindowId, output: ViewId, r: &BuildResult) {
    app.select(output, vec![r.at]);
    let (view, b) = app.both(output);
    view.show(&b.rope, r.at.begin(), false);
    let flags = crate::files::OpenFlags { at: Some((r.line, r.column.max(1))), ..Default::default() };
    app.open_file(w, &r.file, flags);
}
