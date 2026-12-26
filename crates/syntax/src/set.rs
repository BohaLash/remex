//! The collection of available syntaxes and their compiled contexts.

use crate::grammar::{Action, CtxRef, Grammar, RawContext, RawPattern};
use crate::scope::Atom;
use remex_config::{Packages, Value, json, plist, yaml};
use remex_regex::{Captures, Options, Regex, Scratch};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

/// What is known about a syntax without loading its rules.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyntaxInfo {
    pub path: String,
    pub name: String,
    pub scope: String,
    pub hidden: bool,
    pub extensions: Vec<String>,
    pub first_line_match: Option<String>,
}

pub(crate) struct Targets {
    refs: Vec<CtxRef>,
    linked: OnceLock<Box<[Arc<Context>]>>,
}

pub(crate) enum Act {
    None,
    Push(Targets),
    Set(Targets),
    Embed {
        target: Targets,
        scope: Option<Box<[Atom]>>,
        escape: Option<String>,
        escape_captures: CaptureScopes,
    },
    Branch {
        point: Arc<str>,
        targets: Targets,
    },
    Fail(Arc<str>),
}

pub(crate) type CaptureScopes = Arc<Vec<(usize, Box<[Atom]>)>>;

pub(crate) struct Pattern {
    source: String,
    regex: OnceLock<Option<Regex>>,
    pub scope: Box<[Atom]>,
    pub captures: CaptureScopes,
    pub pop: usize,
    pub act: Act,
    pub with_prototype: Option<Targets>,
    pub version: i64,
    /// Path of the syntax the pattern was written in, for local references.
    origin: Arc<str>,
}

pub(crate) struct Context {
    pub id: u32,
    pub meta_scope: Box<[Atom]>,
    pub meta_content_scope: Box<[Atom]>,
    /// The syntax's own scope if this is its main context.
    pub root_scope: Box<[Atom]>,
    pub clear_scopes: usize,
    pub patterns: Vec<Arc<Pattern>>,
    /// Some pattern refers to captures of the match that pushed the context.
    pub needs_captures: OnceLock<bool>,
    matcher: OnceLock<Arc<Matcher>>,
}

pub(crate) enum MatchRegex {
    Shared,
    /// Compiled with captured text filled in. Rare, so it takes little space.
    Own(Box<Regex>),
}

/// All patterns that apply in a stack position, indexed by first byte.
pub(crate) struct Matcher {
    pub patterns: Vec<(Arc<Pattern>, MatchRegex)>,
    /// Number of patterns contributed by each context, prototypes first.
    counts: Vec<usize>,
    /// Index into `lists` for each byte, then for the end of the line; first
    /// at the start of a line and then elsewhere.
    table: [[u16; 257]; 2],
    /// Where a list begins and ends in `tries`.
    lists: Box<[(u32, u32)]>,
    /// Patterns to try, each with the second bytes it allows.
    tries: Box<[(u16, u32)]>,
}

#[derive(Default)]
struct Cache {
    grammars: HashMap<String, Option<Arc<Grammar>>>,
    /// Contexts used by a grammar's prototype, which do not include it.
    no_prototype: HashMap<String, Arc<HashSet<String>>>,
    contexts: HashMap<(String, String), Arc<Context>>,
    matchers: HashMap<(Vec<u32>, Vec<String>), Arc<Matcher>>,
    escapes: HashMap<String, Option<Arc<Regex>>>,
    patterns: HashMap<(usize, String), Arc<Pattern>>,
}

pub struct SyntaxSet {
    packages: Arc<Packages>,
    infos: Vec<SyntaxInfo>,
    by_path: HashMap<String, usize>,
    by_scope: HashMap<String, usize>,
    chosen: Vec<(String, usize)>,
    first_line: OnceLock<Vec<(usize, Regex)>>,
    empty: OnceLock<Arc<Context>>,
    cache: Mutex<Cache>,
}

/// Backreferences that stand for captures of the match that pushed the
/// context, as byte ranges and group numbers. In patterns that only pop, and
/// in escapes, those are all of them (`pops`). Elsewhere a group of the
/// pattern itself takes precedence if it was closed before the reference.
fn foreign_refs(re: &str, pops: bool) -> Vec<(std::ops::Range<usize>, usize)> {
    let b = re.as_bytes();
    let mut out = Vec::new();
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut closed: Vec<usize> = Vec::new();
    let mut groups = 0;
    let mut in_class = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += 1;
                if let Some(d @ b'1'..=b'9') = b.get(i) {
                    let n = (d - b'0') as usize;
                    if !in_class && (pops || !closed.contains(&n)) {
                        out.push((i - 1..i + 1, n));
                    }
                }
            }
            b'[' => in_class = true,
            b']' => in_class = false,
            b'(' if !in_class => {
                let named = re[i..].starts_with("(?<") && !matches!(b.get(i + 3), Some(b'=' | b'!'));
                let captures = b.get(i + 1) != Some(&b'?') || named;
                groups += captures as usize;
                open.push(captures.then_some(groups));
            }
            b')' if !in_class => closed.extend(open.pop().flatten()),
            _ => {}
        }
        i += 1;
    }
    out
}

/// Fills in the escaped text of the pushing match for foreign references.
pub(crate) fn substitute(re: &str, pops: bool, captured: &[String]) -> String {
    let mut out = re.to_owned();
    for (range, n) in foreign_refs(re, pops).into_iter().rev() {
        let text = remex_regex::escape(captured.get(n).map_or("", String::as_str));
        out.replace_range(range, &format!("(?:{text})"));
    }
    out
}

/// Where the text of a syntax has a context, or the inline one with a number.
fn find_context(text: &str, name: &str) -> Option<(usize, usize)> {
    let mut left = name.split_once('#').map(|(_, n)| n.parse::<usize>().unwrap_or(0));
    let used = |l: &str| !l.trim_start().starts_with('#') && !l.trim().is_empty();
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.iter().position(|l| l.starts_with("contexts:"))? + 1;
    for (i, line) in lines.iter().enumerate().skip(from) {
        let Some((key, value)) = line.split_once(':').filter(|_| used(line)) else { continue };
        let column = key.chars().count() + 1;
        let key = key.trim_start_matches([' ', '-']);
        let Some(n) = &mut left else {
            if key.trim_matches(['"', '\'']) == name && !line.trim_start().starts_with('-') {
                // Sublime counts one more for this one.
                return Some((i + 1, column + (name == "main") as usize));
            }
            continue;
        };
        let next = lines[i + 1..].iter().find(|l| used(l)).map_or("", |l| l.trim_start());
        let inline = value.trim().is_empty() && next.starts_with('-') && next.contains(':');
        if matches!(key, "push" | "set" | "branch" | "with_prototype")
            && inline
            && !next.starts_with("- scope:")
        {
            *n = n.saturating_sub(1);
            if *n == 0 {
                return Some((i + 1, column));
            }
        }
    }
    None
}

impl Pattern {
    pub fn regex(&self) -> Option<&Regex> {
        self.regex
            .get_or_init(|| match self.compile(&self.source) {
                Ok(r) => Some(r),
                Err(e) => {
                    eprintln!("remex: {}: {e} in {:?}", self.origin, self.source);
                    None
                }
            })
            .as_ref()
    }

    fn compile(&self, source: &str) -> Result<Regex, remex_regex::Error> {
        // An empty match without an effect is useless; the pattern may still
        // match something with another alternative.
        let inert = self.pop == 0 && matches!(self.act, Act::None);
        Regex::with_options(source, Options { not_empty: inert, ..Options::default() })
    }

    pub fn describe(&self) -> String {
        let act = match &self.act {
            Act::None => "",
            Act::Push(_) => "push",
            Act::Set(_) => "set",
            Act::Embed { .. } => "embed",
            Act::Branch { .. } => "branch",
            Act::Fail(_) => "fail",
        };
        format!("{act} {:?}", self.source.chars().take(120).collect::<String>())
    }

    fn uses_pushed_captures(&self) -> bool {
        !foreign_refs(&self.source, self.only_pops()).is_empty()
    }

    fn only_pops(&self) -> bool {
        self.pop > 0 && matches!(self.act, Act::None)
    }
}

impl Context {
    pub fn needs_captures(&self) -> bool {
        *self.needs_captures.get_or_init(|| self.patterns.iter().any(|p| p.uses_pushed_captures()))
    }
}

fn regex((p, own): &(Arc<Pattern>, MatchRegex)) -> Option<&Regex> {
    match own {
        MatchRegex::Own(r) => Some(r),
        MatchRegex::Shared => p.regex(),
    }
}

impl Matcher {
    fn new(contexts: &[&Arc<Context>], captured: &[String]) -> Matcher {
        let mut patterns = Vec::new();
        let mut counts = Vec::new();
        for c in contexts {
            let before = patterns.len();
            for p in &c.patterns {
                let re = if c.needs_captures() && p.uses_pushed_captures() {
                    match p.compile(&substitute(&p.source, p.only_pops(), captured)) {
                        Ok(r) => MatchRegex::Own(Box::new(r)),
                        Err(_) => continue,
                    }
                } else {
                    MatchRegex::Shared
                };
                patterns.push((p.clone(), re));
            }
            counts.push(patterns.len() - before);
        }
        let mut table = [[0; 257]; 2];
        // Most bytes share their list with others.
        let (mut lists, mut tries, mut list) = (Vec::<(u32, u32)>::new(), Vec::new(), Vec::new());
        let regexes: Vec<_> = (0..).zip(&patterns).filter_map(|(i, p)| Some((i, regex(p)?))).collect();
        for (inside, b) in [false, true].into_iter().flat_map(|i| (0..=256usize).map(move |b| (i, b))) {
            list.clear();
            list.extend(regexes.iter().filter_map(|&(i, r)| match u8::try_from(b) {
                _ if inside && r.is_at_line_start() => None,
                // Zero would leave it out at the end of the text too.
                Ok(b) => r.first_bytes().contains(b).then(|| (i, r.second_bytes(b).max(1))),
                Err(_) => r.can_match_at_end().then_some((i, u32::MAX)),
            }));
            let known = lists.iter().position(|l| tries[l.0 as usize..l.1 as usize] == list[..]);
            let i = known.unwrap_or_else(|| {
                let from = tries.len() as u32;
                tries.extend_from_slice(&list);
                lists.push((from, tries.len() as u32));
                lists.len() - 1
            });
            table[inside as usize][b] = i as u16;
        }
        Matcher { patterns, counts, table, lists: lists.into(), tries: tries.into() }
    }

    /// Index of the `with_prototype` context a pattern came from, if any.
    pub fn prototype_of(&self, pattern: usize) -> Option<usize> {
        let mut end = 0;
        let owner = self.counts.iter().position(|n| {
            end += n;
            pattern < end
        })?;
        (owner + 1 < self.counts.len()).then_some(owner)
    }

    /// Finds the leftmost match in `text[from..]`; among matches at the same
    /// place the pattern listed first wins.
    /// Matches for which `skip(position, pattern)` holds are ignored. With
    /// `at_end`, empty matches at the end of the text are found as well.
    pub fn find(
        &self,
        text: &[u8],
        from: usize,
        scratch: &mut Scratch,
        caps: &mut Captures,
        at_end: bool,
        skip: &dyn Fn(usize, u16) -> bool,
    ) -> Option<usize> {
        let mut at = from;
        while at < text.len() || (at_end && at == text.len()) {
            let b = text.get(at).map_or(256, |&b| b as usize);
            // Lines have their only line break at the end.
            let second = text.get(at + 1).map_or(u32::MAX, |b| 1 << (b & 31));
            let (first, last) = self.lists[self.table[(at > 0) as usize][b] as usize];
            for &(i, allowed) in &self.tries[first as usize..last as usize] {
                if allowed & second == 0 {
                    continue;
                }
                let Some(re) = regex(&self.patterns[i as usize]) else { continue };
                let hit = re.match_at(text, at, from, scratch, caps);
                if hit && !skip(at, i) {
                    return Some(i as usize);
                }
            }
            at += 1;
            while at < text.len() && (text[at] as i8) < -0x40 {
                at += 1;
            }
        }
        None
    }
}

impl Targets {
    fn new(refs: Vec<CtxRef>) -> Targets {
        Targets { refs, linked: OnceLock::new() }
    }

    pub fn get(&self, set: &SyntaxSet, from: &Pattern) -> &[Arc<Context>] {
        self.linked.get_or_init(|| self.refs.iter().map(|r| set.resolve(r, &from.origin)).collect())
    }
}

fn list_of(v: &Value, key: &str) -> Vec<String> {
    v.get(key).map_or(&[][..], Value::items).iter().filter_map(Value::to_text).collect()
}

/// Keeps only the header of a syntax file, so indexing stays cheap.
fn header(text: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        let top = line.as_bytes()[0];
        if !matches!(top, b' ' | b'\t' | b'\n' | b'\r' | b'#' | b'-') {
            skipping = line.starts_with("contexts:") || line.starts_with("variables:");
        }
        if !skipping {
            out.push_str(line);
        }
    }
    out
}

impl SyntaxInfo {
    /// The name that settings of the syntax have.
    pub fn file_stem(&self) -> &str {
        let file = self.path.rsplit('/').next().unwrap_or("");
        file.rsplit_once('.').map_or(file, |f| f.0)
    }

    /// Reads the metadata of a syntax from its source text.
    pub fn read(path: &str, text: &str) -> Option<SyntaxInfo> {
        let v = if path.ends_with(".sublime-syntax") {
            match yaml::parse(&header(text)) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("remex: {path}: {e}");
                    return None;
                }
            }
        } else {
            plist::parse(text)?
        };
        let file = path.rsplit('/').next().unwrap_or(path);
        let stem = file.rsplit_once('.').map_or(file, |f| f.0);
        let mut extensions = list_of(&v, "file_extensions");
        extensions.extend(list_of(&v, "hidden_file_extensions"));
        extensions.extend(list_of(&v, "fileTypes"));
        Some(SyntaxInfo {
            path: path.to_owned(),
            name: v.get("name").and_then(Value::to_text).unwrap_or_else(|| stem.to_owned()),
            scope: v.str("scope").or(v.str("scopeName")).unwrap_or("").to_owned(),
            hidden: v.get("hidden").is_some_and(Value::truthy),
            extensions,
            first_line_match: v.str("first_line_match").or(v.str("firstLineMatch")).map(str::to_owned),
        })
    }

    pub fn to_value(&self) -> Value {
        let ext = self.extensions.iter().map(|e| Value::Str(e.clone())).collect::<Vec<_>>();
        Value::Array(vec![
            self.path.clone().into(),
            self.name.clone().into(),
            self.scope.clone().into(),
            self.hidden.into(),
            ext.into(),
            self.first_line_match.clone().into(),
        ])
    }

    pub fn from_value(v: &Value) -> Option<SyntaxInfo> {
        let [path, name, scope, hidden, ext, first] = v.as_array()? else { return None };
        Some(SyntaxInfo {
            path: path.to_text()?,
            name: name.to_text()?,
            scope: scope.to_text()?,
            hidden: hidden.truthy(),
            extensions: ext.items().iter().filter_map(Value::to_text).collect(),
            first_line_match: first.to_text(),
        })
    }
}

/// Serializes an index so that it can be cached between launches.
pub fn index_to_json(infos: &[SyntaxInfo]) -> String {
    json::to_string(&Value::Array(infos.iter().map(SyntaxInfo::to_value).collect()))
}

impl SyntaxSet {
    /// Scans all packages. `known` may hold metadata from an earlier scan or
    /// from build time, which saves reading those files again.
    pub fn load(packages: Arc<Packages>, known: Vec<SyntaxInfo>) -> SyntaxSet {
        let known: HashMap<String, SyntaxInfo> = known.into_iter().map(|i| (i.path.clone(), i)).collect();
        let mut infos = Vec::new();
        for path in packages.find(|f| {
            f.ends_with(".sublime-syntax") || f.ends_with(".tmLanguage") || f.ends_with(".hidden-tmLanguage")
        }) {
            let info = match known.get(&path).filter(|_| packages.is_bundled(&path)) {
                Some(i) => Some(i.clone()),
                None => packages.read_text(&path).and_then(|t| SyntaxInfo::read(&path, &t)),
            };
            infos.extend(info);
        }
        SyntaxSet::from_infos(packages, infos)
    }

    pub fn from_infos(packages: Arc<Packages>, mut infos: Vec<SyntaxInfo>) -> SyntaxSet {
        // A `.sublime-syntax` replaces a `.tmLanguage` of the same name.
        let modern: HashSet<String> =
            infos.iter().filter_map(|i| i.path.strip_suffix(".sublime-syntax")).map(str::to_owned).collect();
        infos.retain(|i| {
            i.path.ends_with(".sublime-syntax")
                || i.path.rsplit_once('.').is_none_or(|(stem, _)| !modern.contains(stem))
        });
        let mut by_scope = HashMap::new();
        for (i, info) in infos.iter().enumerate() {
            // Prefer visible syntaxes when several declare the same scope.
            let slot = by_scope.entry(info.scope.clone()).or_insert(i);
            if infos[*slot].hidden && !info.hidden {
                *slot = i;
            }
        }
        let chosen = SyntaxSet::chosen(&packages, &infos);
        let by_path = infos.iter().enumerate().map(|(i, s)| (s.path.clone(), i)).collect();
        SyntaxSet {
            packages,
            infos,
            by_path,
            by_scope,
            chosen,
            first_line: OnceLock::new(),
            empty: OnceLock::new(),
            cache: Mutex::default(),
        }
    }

    /// Extensions with the syntax that the user wants for them: the settings of
    /// a syntax may have a list `extensions`.
    fn chosen(packages: &Packages, infos: &[SyntaxInfo]) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        for file in packages.package_files("User") {
            let Some(name) = file.strip_suffix(".sublime-settings") else { continue };
            let Some(i) = infos.iter().rposition(|s| s.file_stem() == name) else { continue };
            let path = format!("Packages/User/{file}");
            let list =
                packages.read_json(&path).and_then(|v| v.get("extensions").cloned()).unwrap_or_default();
            out.extend(list.items().iter().filter_map(|e| Some((e.as_str()?.to_owned(), i))));
        }
        out
    }

    pub fn syntaxes(&self) -> &[SyntaxInfo] {
        &self.infos
    }

    pub fn by_path(&self, path: &str) -> Option<&SyntaxInfo> {
        self.by_path.get(path).map(|&i| &self.infos[i])
    }

    /// What plugins mean: a path, also with the ending that it had in older
    /// versions, only the name of a file, or `scope:` with a scope.
    pub fn by_any_name(&self, name: &str) -> Option<&SyntaxInfo> {
        if let Some(scope) = name.strip_prefix("scope:") {
            return self.by_scope(scope);
        }
        if let Some(found) = self.by_path(name) {
            return Some(found);
        }
        let Some((folder, file)) = name.rsplit_once('/') else {
            let last =
                |s: &&SyntaxInfo| s.path.rsplit('/').next().is_some_and(|f| f.eq_ignore_ascii_case(name));
            return self.infos.iter().filter(last).max_by_key(|s| s.path.to_lowercase());
        };
        let newer = file.strip_suffix(".tmLanguage").map(|f| format!("{f}.sublime-syntax"));
        [Some(file), newer.as_deref()].into_iter().flatten().find_map(|file| {
            self.infos.iter().find(|s| {
                s.path.rsplit_once('/').is_some_and(|(d, f)| d == folder && f.eq_ignore_ascii_case(file))
            })
        })
    }

    pub fn by_scope(&self, scope: &str) -> Option<&SyntaxInfo> {
        self.by_scope.get(scope).map(|&i| &self.infos[i])
    }

    pub fn by_name(&self, name: &str) -> Option<&SyntaxInfo> {
        let mut hits = self.infos.iter().filter(|i| i.name.eq_ignore_ascii_case(name));
        let first = hits.next()?;
        if first.hidden { hits.find(|i| !i.hidden).or(Some(first)) } else { Some(first) }
    }

    /// Picks a syntax by file name, longest extension first.
    pub fn by_file_name(&self, file: &str) -> Option<&SyntaxInfo> {
        let mut candidate = Some(file);
        while let Some(ext) = candidate {
            if let Some((_, i)) = self.chosen.iter().find(|(e, _)| e.eq_ignore_ascii_case(ext)) {
                return Some(&self.infos[*i]);
            }
            // `.C` is C++, and `.c` is not.
            let exact = self.by_extension(|e| e == ext);
            if let Some(info) = exact.or_else(|| self.by_extension(|e| e.eq_ignore_ascii_case(ext))) {
                return Some(info);
            }
            candidate = ext.split_once('.').map(|(_, rest)| rest).filter(|r| !r.is_empty());
        }
        None
    }

    /// The last package of the alphabet wins, as in Sublime Text. Among those
    /// that come with the editor the first wins, and in it the last name: `.h`
    /// is C++.
    fn by_extension(&self, is: impl Fn(&str) -> bool) -> Option<&SyntaxInfo> {
        let hits = || self.infos.iter().filter(|i| i.extensions.iter().any(|e| is(e)));
        let package = |i: &SyntaxInfo| i.path.split('/').nth(1).unwrap_or("").to_lowercase();
        let last = hits().max_by_key(|i| package(i))?;
        if !self.packages.is_bundled(&last.path) {
            return Some(last);
        }
        let hits = || hits().filter(|i| self.packages.is_bundled(&i.path));
        let folder = |i: &SyntaxInfo| i.path.rsplit_once('/').map(|(f, _)| f.to_owned());
        let first = folder(hits().next()?);
        hits().filter(|i| folder(i) == first).max_by(|a, b| a.name.cmp(&b.name))
    }

    pub fn by_first_line(&self, line: &str) -> Option<&SyntaxInfo> {
        if line.is_empty() {
            return None;
        }
        let regexes = self.first_line.get_or_init(|| {
            let with =
                self.infos.iter().enumerate().filter_map(|(i, s)| Some((i, s.first_line_match.as_ref()?)));
            with.filter_map(|(i, r)| Some((i, Regex::new(r).ok()?))).collect()
        });
        regexes.iter().rev().find(|(_, r)| r.is_match(line)).map(|(i, _)| &self.infos[*i])
    }

    pub fn detect(&self, file: Option<&str>, first_line: &str) -> Option<&SyntaxInfo> {
        file.and_then(|f| self.by_file_name(f)).or_else(|| self.by_first_line(first_line))
    }

    fn grammar(&self, path: &str) -> Option<Arc<Grammar>> {
        if let Some(g) = self.cache.lock().unwrap().grammars.get(path) {
            return g.clone();
        }
        let grammar = self.load_grammar(path, 0);
        self.publish(path, grammar)
    }

    /// Stores a loaded grammar. If another thread was faster its result is
    /// used, because patterns are identified by their address.
    fn publish(&self, path: &str, g: Option<Arc<Grammar>>) -> Option<Arc<Grammar>> {
        self.cache.lock().unwrap().grammars.entry(path.to_owned()).or_insert(g).clone()
    }

    fn load_grammar(&self, path: &str, depth: usize) -> Option<Arc<Grammar>> {
        let text = self.packages.read_text(path)?;
        if !path.ends_with(".sublime-syntax") {
            return Some(Arc::new(crate::tm::convert(&plist::parse(&text)?)));
        }
        let v = yaml::parse(&text).map_err(|e| eprintln!("remex: {path}: {e}")).ok()?;
        let grammar = Grammar::from_value(&v, path);
        let mut parents = Vec::new();
        for p in &grammar.extends {
            let p = if p.starts_with("Packages/") { p.clone() } else { self.sibling(path, p) };
            let cached = self.cache.lock().unwrap().grammars.get(&p).cloned();
            let parent = match cached {
                Some(g) => g,
                // The depth limit breaks inheritance cycles.
                None if depth < 16 => {
                    let g = self.load_grammar(&p, depth + 1);
                    self.publish(&p, g)
                }
                None => None,
            };
            match parent {
                Some(g) => parents.push(g),
                None => eprintln!("remex: {path}: cannot load parent {p}"),
            }
        }
        Some(Arc::new(if parents.is_empty() { grammar } else { grammar.inherit(&parents) }))
    }

    /// Finds a syntax given by bare file name, preferring the same folder.
    fn sibling(&self, from: &str, file: &str) -> String {
        let dir = from.rsplit_once('/').map_or("", |d| d.0);
        let near = format!("{dir}/{file}");
        if self.by_path.contains_key(&near) {
            return near;
        }
        let suffix = format!("/{file}");
        self.infos.iter().find(|i| i.path.ends_with(&suffix)).map_or(near, |i| i.path.clone())
    }

    fn locate(&self, r: &CtxRef, origin: &str) -> (String, String) {
        match r {
            CtxRef::Local(name) => (origin.to_owned(), name.clone()),
            CtxRef::Scope(scope, name) => {
                let path = self.by_scope(scope).map_or(String::new(), |i| i.path.clone());
                (path, name.clone().unwrap_or_else(|| "main".into()))
            }
            CtxRef::File(path, name) => {
                let path =
                    if path.starts_with("Packages/") { path.clone() } else { self.sibling(origin, path) };
                (path, name.clone().unwrap_or_else(|| "main".into()))
            }
        }
    }

    pub(crate) fn resolve(&self, r: &CtxRef, origin: &str) -> Arc<Context> {
        let (path, name) = self.locate(r, origin);
        self.context(&path, &name)
    }

    /// Contexts that are part of the prototype and so must not include it.
    fn no_prototype(&self, path: &str, g: &Grammar) -> Arc<HashSet<String>> {
        if let Some(s) = self.cache.lock().unwrap().no_prototype.get(path) {
            return s.clone();
        }
        let mut seen = HashSet::new();
        let mut todo = vec!["prototype".to_owned()];
        while let Some(name) = todo.pop() {
            let Some(ctx) = g.contexts.get(&name) else { continue };
            if !seen.insert(name) {
                continue;
            }
            let mut visit = |r: &CtxRef| {
                if let CtxRef::Local(n) = r {
                    todo.push(n.clone());
                }
            };
            for p in &ctx.patterns {
                match p {
                    RawPattern::Include { target, .. } => visit(target),
                    RawPattern::Match(m) => match &m.action {
                        Action::Push(t) | Action::Set(t) | Action::Branch { targets: t, .. } => {
                            t.iter().for_each(&mut visit)
                        }
                        Action::Embed { target, .. } => visit(target),
                        _ => {}
                    },
                }
            }
        }
        let seen = Arc::new(seen);
        self.cache.lock().unwrap().no_prototype.insert(path.to_owned(), seen.clone());
        seen
    }

    fn flatten(
        &self,
        path: &str,
        name: &str,
        trail: &mut Vec<(String, String)>,
        out: &mut Vec<Arc<Pattern>>,
    ) {
        let key = (path.to_owned(), name.to_owned());
        if trail.contains(&key) || trail.len() > 100 {
            return;
        }
        let Some(g) = self.grammar(path) else { return };
        let Some(ctx) = g.contexts.get(name) else {
            eprintln!("remex: {path}: unknown context {name:?}");
            return;
        };
        trail.push(key);
        let origin: Arc<str> = path.into();
        for p in &ctx.patterns {
            match p {
                RawPattern::Include { target, apply_prototype } => {
                    let (path, name) = self.locate(target, path);
                    if *apply_prototype
                        && self.grammar(&path).is_some_and(|g| g.contexts.contains_key("prototype"))
                    {
                        self.flatten(&path, "prototype", trail, out);
                    }
                    self.flatten(&path, &name, trail, out);
                }
                RawPattern::Match(m) => {
                    let key = (Arc::as_ptr(m) as usize, path.to_owned());
                    let cached = self.cache.lock().unwrap().patterns.get(&key).cloned();
                    let pattern = cached.unwrap_or_else(|| {
                        let p = Arc::new(self.pattern(&g, m, &origin));
                        self.cache.lock().unwrap().patterns.insert(key, p.clone());
                        p
                    });
                    out.push(pattern);
                }
            }
        }
        trail.pop();
    }

    fn pattern(&self, g: &Grammar, m: &crate::grammar::RawMatch, origin: &Arc<str>) -> Pattern {
        let caps = |c: &[(usize, String)]| -> CaptureScopes {
            Arc::new(c.iter().map(|(i, s)| (*i, Atom::list(s))).collect())
        };
        let act = match &m.action {
            Action::None => Act::None,
            Action::Push(t) => Act::Push(Targets::new(t.clone())),
            Action::Set(t) => Act::Set(Targets::new(t.clone())),
            Action::Embed { target, scope, escape, escape_captures } => Act::Embed {
                target: Targets::new(vec![target.clone()]),
                scope: scope.as_deref().map(Atom::list),
                escape: escape.as_ref().map(|e| g.expand(e, 0)),
                escape_captures: caps(escape_captures),
            },
            Action::Branch { point, targets } => {
                Act::Branch { point: point.as_str().into(), targets: Targets::new(targets.clone()) }
            }
            Action::Fail(p) => Act::Fail(p.as_str().into()),
        };
        Pattern {
            source: g.expand(&m.regex, 0),
            regex: OnceLock::new(),
            scope: Atom::list(&m.scope),
            captures: caps(&m.captures),
            pop: m.pop,
            act,
            with_prototype: m.with_prototype.clone().map(|n| Targets::new(vec![CtxRef::Local(n)])),
            version: g.version,
            origin: origin.clone(),
        }
    }

    pub(crate) fn context(&self, path: &str, name: &str) -> Arc<Context> {
        let key = (path.to_owned(), name.to_owned());
        if let Some(c) = self.cache.lock().unwrap().contexts.get(&key) {
            return c.clone();
        }
        let empty = RawContext::default();
        let grammar = self.grammar(path);
        let raw = grammar.as_ref().and_then(|g| g.contexts.get(name)).unwrap_or(&empty);
        let mut patterns = Vec::new();
        if let Some(g) = &grammar {
            if g.contexts.contains_key("prototype")
                && raw.include_prototype.unwrap_or(true)
                && !self.no_prototype(path, g).contains(name)
            {
                self.flatten(path, "prototype", &mut vec![], &mut patterns);
            }
            self.flatten(path, name, &mut vec![], &mut patterns);
        }
        let root_scope = match &grammar {
            Some(g) if name == "main" => Atom::list(&g.scope),
            _ => Box::default(),
        };
        let mut cache = self.cache.lock().unwrap();
        let ctx = Arc::new(Context {
            id: cache.contexts.len() as u32,
            meta_scope: Atom::list(&raw.meta_scope),
            meta_content_scope: Atom::list(&raw.meta_content_scope),
            root_scope,
            clear_scopes: raw.clear_scopes,
            patterns,
            needs_captures: OnceLock::new(),
            matcher: OnceLock::new(),
        });
        // Another thread may have been faster; ids must stay unique.
        cache.contexts.entry(key).or_insert(ctx).clone()
    }

    /// The matcher for a context below the given `with_prototype` contexts.
    pub(crate) fn matcher(
        &self,
        ctx: &Arc<Context>,
        protos: &[Arc<Context>],
        captured: impl Fn() -> Vec<String>,
    ) -> Arc<Matcher> {
        let dynamic = ctx.needs_captures() || protos.iter().any(|p| p.needs_captures());
        if protos.is_empty() && !dynamic {
            return ctx.matcher.get_or_init(|| Arc::new(Matcher::new(&[ctx], &[]))).clone();
        }
        let ids = protos.iter().chain([ctx]).map(|c| c.id).collect();
        let key = (ids, if dynamic { captured() } else { vec![] });
        if let Some(m) = self.cache.lock().unwrap().matchers.get(&key) {
            return m.clone();
        }
        let all: Vec<_> = protos.iter().chain([ctx]).collect();
        let m = Arc::new(Matcher::new(&all, &key.1));
        self.cache.lock().unwrap().matchers.entry(key).or_insert(m).clone()
    }

    /// Path and name of the context that a matcher was made for.
    pub(crate) fn origin_of(&self, m: &Arc<Matcher>) -> Option<(String, String)> {
        let cache = self.cache.lock().unwrap();
        let shared = cache.matchers.iter().find(|(_, x)| Arc::ptr_eq(x, m)).and_then(|(k, _)| k.0.last());
        let own = |c: &Context| c.matcher.get().is_some_and(|x| Arc::ptr_eq(x, m));
        let mut contexts = cache.contexts.iter();
        contexts.find(|(_, c)| shared.map_or_else(|| own(c), |id| c.id == *id)).map(|(k, _)| k.clone())
    }

    /// The file that a context is written in, with its line and column there,
    /// which count from one. They are zero in formats without contexts.
    pub fn place_of(&self, path: &str, name: &str) -> (String, usize, usize) {
        let mut files = match name.split_once('#') {
            Some((file, _)) => vec![file.to_owned()],
            None => vec![path.to_owned()],
        };
        let mut i = 0;
        while let Some(file) = files.get(i).cloned() {
            let text = self.packages.read_text(&file).unwrap_or_default();
            if let Some((line, column)) = find_context(&text, name) {
                return (file, line, column);
            }
            let parents = self.grammar(&file).map_or(vec![], |g| g.extends.clone());
            files.extend(parents.iter().map(|p| self.locate(&CtxRef::File(p.clone(), None), &file).0));
            i += 1;
            if i > 20 {
                break;
            }
        }
        (path.to_owned(), 0, 0)
    }

    /// What is wrong with a syntax: patterns that cannot be read, and contexts
    /// that are not there. Parsing skips those, and tells about them only if it
    /// gets to them.
    pub fn problems(&self, path: &str) -> Vec<String> {
        let Some(grammar) = self.grammar(path) else { return vec!["cannot be read".into()] };
        let mut out = Vec::new();
        let mut names: Vec<_> = grammar.contexts.keys().collect();
        names.sort();
        for name in names {
            for p in &self.context(path, name).patterns {
                let source = substitute(&p.source, p.only_pops(), &[]);
                out.extend(p.compile(&source).err().map(|e| format!("{e} in {:?}", p.source)));
                let targets = match &p.act {
                    Act::Embed { target, escape, .. } => {
                        let re = escape.as_ref().map(|e| (e, Regex::new(&substitute(e, true, &[]))));
                        out.extend(re.and_then(|(e, r)| Some(format!("{} in {e:?}", r.err()?))));
                        target
                    }
                    Act::Push(t) | Act::Set(t) | Act::Branch { targets: t, .. } => t,
                    Act::None | Act::Fail(_) => continue,
                };
                for r in &targets.refs {
                    let (path, name) = self.locate(r, &p.origin);
                    if self.grammar(&path).is_some_and(|g| !g.contexts.contains_key(&name)) {
                        out.push(format!("no context {name:?} in {path}"));
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// A context without any patterns.
    pub(crate) fn empty_context(&self) -> Arc<Context> {
        self.empty
            .get_or_init(|| {
                Arc::new(Context {
                    id: u32::MAX,
                    meta_scope: Box::default(),
                    meta_content_scope: Box::default(),
                    root_scope: Box::default(),
                    clear_scopes: 0,
                    patterns: vec![],
                    needs_captures: OnceLock::new(),
                    matcher: OnceLock::new(),
                })
            })
            .clone()
    }

    pub(crate) fn escape(&self, source: String) -> Option<Arc<Regex>> {
        if let Some(r) = self.cache.lock().unwrap().escapes.get(&source) {
            return r.clone();
        }
        let re = match Regex::new(&source) {
            Ok(r) => Some(Arc::new(r)),
            Err(e) => {
                eprintln!("remex: bad escape pattern {source:?}: {e}");
                None
            }
        };
        self.cache.lock().unwrap().escapes.entry(source).or_insert(re).clone()
    }
}
