//! Completions from the text, snippets, completion files and plugins.

use crate::app::App;
use crate::fuzzy::Fuzzy;
use crate::motion as m;
use crate::plugin::Event;
use crate::snippet::SnippetFile;
use crate::symbols::Kind;
use crate::view::ViewId;
use remex_config::{Map, Value};
use remex_syntax::Selector;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completion {
    pub trigger: String,
    /// Inserted as a snippet unless `plain`.
    pub contents: String,
    pub plain: bool,
    /// `contents` is a command with its arguments, which does the rest.
    pub command: bool,
    /// The command wants the word to stay as it was when the plugin was asked.
    pub keep_prefix: bool,
    pub annotation: String,
    pub details: String,
    pub kind: Kind,
}

/// What a plugin wants for the list, besides its own items.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wishes {
    /// No words of the text.
    pub no_words: bool,
    /// No snippets, and nothing from completion files.
    pub no_files: bool,
    /// To be asked again as the user types.
    pub dynamic: bool,
    /// Its items are in the right order already.
    pub ordered: bool,
}

impl Wishes {
    /// Reads the flags of the API of Sublime Text.
    pub fn from_flags(flags: i64) -> Wishes {
        let has = |bit: i64| flags & bit != 0;
        Wishes { no_words: has(8), no_files: has(16), dynamic: has(32), ordered: has(128) }
    }
}

/// A source with the scopes it is for.
struct Source {
    selector: Selector,
    items: Vec<Completion>,
}

#[derive(Default)]
struct Static {
    snippets: Vec<Source>,
    files: Vec<Source>,
}

#[derive(Clone, Debug)]
pub struct Shown {
    pub item: Completion,
    /// Matched letters of the trigger.
    pub at: Vec<usize>,
}

#[derive(Default)]
pub struct Completions {
    sources: Option<Rc<Static>>,
    view: Option<ViewId>,
    /// Items of plugins, and whether they stay in their order.
    given: Vec<(Completion, bool)>,
    /// Snippets and items of files.
    files: Vec<Completion>,
    words: Vec<Completion>,
    pub shown: Vec<Shown>,
    pub selected: usize,
    /// Start of the word being completed at the first cursor.
    pub start: usize,
    /// Tells answers of plugins to old questions apart.
    request: u64,
    /// Plugins are asked again as the user types.
    dynamic: bool,
    /// How long the word was at the last question, and at the one that `given`
    /// answers.
    asked: usize,
    answered: usize,
    /// `given` answers an older question, and goes once there is an answer.
    stale: bool,
    /// The item that plugins were told of last, by its contents, and the HTML
    /// that one of them has about it.
    told: Option<String>,
    pub about: Option<String>,
    /// A command completes the text right now.
    committing: bool,
}

impl Completions {
    pub fn is_visible(&self, view: ViewId) -> bool {
        self.view == Some(view) && !self.shown.is_empty()
    }

    pub fn view(&self) -> Option<ViewId> {
        self.view.filter(|_| !self.shown.is_empty())
    }

    pub fn hide(&mut self) {
        self.view = None;
        self.given.clear();
        self.files.clear();
        self.words.clear();
        self.dynamic = false;
        self.shown.clear();
        (self.told, self.about) = (None, None);
    }

    /// Packages changed.
    pub fn forget(&mut self) {
        self.sources = None;
        self.hide();
    }
}

fn load(app: &App) -> Static {
    let p = &app.prefs.packages;
    let mut out = Static::default();
    for path in p.with_extension("sublime-snippet") {
        let Some(s) = p.read_text(&path).and_then(|t| SnippetFile::parse(&t)) else { continue };
        let name = path.rsplit('/').next().unwrap_or("").trim_end_matches(".sublime-snippet");
        let label = if s.description.is_empty() { name.to_owned() } else { s.description };
        out.snippets.push(Source {
            selector: Selector::new(&s.scope),
            items: vec![Completion {
                trigger: s.trigger,
                contents: s.content,
                annotation: label,
                kind: Kind::Snippet,
                ..Completion::default()
            }],
        });
    }
    for path in p.with_extension("sublime-completions") {
        let Some(v) = p.read_json(&path) else { continue };
        let items =
            v.get("completions").map_or(&[][..], Value::items).iter().filter_map(from_value).collect();
        out.files.push(Source { selector: Selector::new(v.str("scope").unwrap_or("")), items });
    }
    out
}

/// Reads an entry of a completions file, or one returned by a plugin.
pub fn from_value(v: &Value) -> Option<Completion> {
    if let Some(s) = v.as_str() {
        return Some(Completion {
            trigger: s.into(),
            contents: s.into(),
            plain: true,
            ..Completion::default()
        });
    }
    if let Some(a) = v.as_array() {
        // `[trigger, contents]`, with an annotation behind a tab.
        let trigger = a.first()?.as_str()?;
        let (trigger, annotation) = trigger.split_once('\t').unwrap_or((trigger, ""));
        let contents = a.get(1).and_then(Value::as_str).unwrap_or(trigger);
        return Some(Completion {
            trigger: trigger.into(),
            contents: contents.into(),
            annotation: annotation.into(),
            ..Completion::default()
        });
    }
    let trigger = v.str("trigger")?;
    let (trigger, note) = trigger.split_once('\t').unwrap_or((trigger, ""));
    let kind = v.get("kind").map_or(Kind::Ambiguous, kind_of);
    Some(Completion {
        trigger: trigger.into(),
        contents: v.str("contents").unwrap_or(trigger).into(),
        plain: v.str("completion_format") == Some("text"),
        command: v.str("completion_format") == Some("command"),
        keep_prefix: v.bool("keep_prefix").unwrap_or(false),
        annotation: v.str("annotation").unwrap_or(note).into(),
        details: strip_tags(&without_commands(v.str("details").unwrap_or(""))),
        kind,
    })
}

const KINDS: [Kind; 9] = [
    Kind::Ambiguous,
    Kind::Keyword,
    Kind::Type,
    Kind::Function,
    Kind::Namespace,
    Kind::Navigation,
    Kind::Markup,
    Kind::Variable,
    Kind::Snippet,
];

/// Reads a kind given by name or number, alone or with a letter and a text.
pub fn kind_of(v: &Value) -> Kind {
    match v {
        Value::Str(k) => kind_named(k),
        Value::Int(i) => KINDS.get(*i as usize).copied().unwrap_or_default(),
        Value::Array(k) => k.first().map_or(Kind::Ambiguous, kind_of),
        _ => Kind::Ambiguous,
    }
}

pub fn kind_number(k: Kind) -> i64 {
    KINDS.iter().position(|x| *x == k).unwrap_or(0) as i64
}

fn kind_named(name: &str) -> Kind {
    match name {
        "keyword" => Kind::Keyword,
        "type" => Kind::Type,
        "function" => Kind::Function,
        "namespace" => Kind::Namespace,
        "navigation" => Kind::Navigation,
        "markup" => Kind::Markup,
        "variable" => Kind::Variable,
        "snippet" => Kind::Snippet,
        _ => Kind::Ambiguous,
    }
}

/// Drops links that run a command, as the details are not clickable.
fn without_commands(details: &str) -> String {
    let is_link = |part: &&str| !(part.starts_with("<a href='subl:") && part.ends_with("</a>"));
    details.split(" | ").filter(is_link).collect::<Vec<_>>().join(" | ")
}

/// Details may contain a little markup.
pub fn strip_tags(s: &str) -> String {
    let (mut out, mut inside) = (String::new(), false);
    for c in s.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    remex_config::xml::unescape(&out)
}

fn sources(app: &mut App) -> Rc<Static> {
    if app.completions.sources.is_none() {
        app.completions.sources = Some(Rc::new(load(app)));
    }
    app.completions.sources.clone().expect("just loaded")
}

/// The snippet whose trigger is right before the first cursor.
pub fn snippet_at_cursor(app: &mut App, v: ViewId) -> Option<Completion> {
    if app.view(v).is_widget() || app.view(v).selection.has_text() {
        return None;
    }
    let sources = sources(app);
    let at = app.view(v).selection.first().b;
    let b = app.buffer_mut(v);
    let before = b.rope.text(b.rope.line_start(at).max(at.saturating_sub(100))..at);
    let mut scopes = None;
    // Later packages win, and longer triggers over shorter ones.
    let mut best: Option<Completion> = None;
    for s in &sources.snippets {
        let c = &s.items[0];
        if c.trigger.is_empty() || !before.ends_with(&c.trigger) {
            continue;
        }
        let left = before[..before.len() - c.trigger.len()].chars().next_back();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        if left.is_some_and(word) && c.trigger.starts_with(word) {
            continue;
        }
        let scopes = *scopes.get_or_insert_with(|| b.scope_at(at));
        if s.selector.matches(scopes) && best.as_ref().is_none_or(|b| c.trigger.len() >= b.trigger.len()) {
            best = Some(c.clone());
        }
    }
    best
}

pub fn expand_snippet(app: &mut App, v: ViewId) {
    let Some(s) = snippet_at_cursor(app, v) else { return };
    let n = s.trigger.len();
    let rope = app.rope(v);
    let ends = |at: usize| at >= n && rope.bytes(at - n..at) == s.trigger.as_bytes();
    let ranges =
        app.view(v).selection.iter().map(|r| if ends(r.b) { r.b - n..r.b } else { r.b..r.b }).collect();
    crate::cmd_snippet::insert(app, v, &s.contents, ranges, &HashMap::new());
}

/// Words of the buffer near the cursor and of other open files.
pub(crate) fn words(app: &App, v: ViewId, prefix: &str, at: usize) -> Vec<Completion> {
    const NEAR: usize = 256 * 1024;
    let mut seen: HashSet<String> = HashSet::from([prefix.to_owned()]);
    let mut out = Vec::new();
    let mask = prefix.chars().next().map(|c| c.to_ascii_lowercase());
    let mut scan = |text: &str, out: &mut Vec<Completion>| {
        for w in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            let fits = w.len() >= 3 && w.len() <= 80 && !w.starts_with(|c: char| c.is_ascii_digit());
            let first = w.chars().any(|c| Some(c.to_ascii_lowercase()) == mask);
            if fits && (mask.is_none() || first) && !seen.contains(w) {
                seen.insert(w.to_owned());
                out.push(Completion {
                    trigger: w.into(),
                    contents: w.into(),
                    plain: true,
                    ..Completion::default()
                });
            }
        }
    };
    let rope = &app.buffer(v).rope;
    let from = rope.floor_char(at.saturating_sub(NEAR));
    let start = rope.floor_char(at.saturating_sub(prefix.len())).max(from);
    scan(&rope.text_lossless(from..start), &mut out);
    out.reverse();
    scan(&rope.text_lossless(at..rope.floor_char((at + NEAR).min(rope.len()))), &mut out);
    let syntax = app.buffer(v).syntax();
    let same = app
        .buffers
        .values()
        .filter(|b| b.id != app.view(v).buffer && b.syntax() == syntax && b.file.is_some());
    for b in same.take(20) {
        scan(&b.rope.text_lossless(0..b.rope.floor_char(b.rope.len().min(NEAR))), &mut out);
    }
    out
}

pub fn command(app: &mut App, v: ViewId, args: &Value) {
    let default = args.str("default").map(str::to_owned);
    if args.bool("snippets_only").unwrap_or(false) {
        if snippet_at_cursor(app, v).is_some() {
            expand_snippet(app, v);
        } else if let Some(d) = default {
            insert_text(app, v, &d);
        }
        return;
    }
    // Tab completes with the best match right away.
    if args.bool("mini").unwrap_or(false) {
        return insert_best(app, v, args);
    }
    open(app, v, false);
}

/// Completes with the best match, or inserts a default if there is none.
pub fn insert_best(app: &mut App, v: ViewId, args: &Value) {
    if snippet_at_cursor(app, v).is_some() {
        return expand_snippet(app, v);
    }
    open(app, v, false);
    if !app.completions.shown.is_empty() {
        return commit(app, v);
    }
    app.completions.hide();
    if let Some(d) = args.str("default") {
        insert_text(app, v, d);
    }
}

fn insert_text(app: &mut App, v: ViewId, text: &str) {
    let mut args = Map::new();
    args.insert("characters", text);
    crate::cmd_text::run(app, v, "insert", &Value::Object(args));
}

fn open(app: &mut App, v: ViewId, typing: bool) {
    let rope = app.rope(v);
    let view = app.view(v);
    let at = view.selection.first().b;
    let word = m::word_before(&rope, at, &view.options);
    let prefix = rope.text(word.clone());
    let scopes = app.buffer_mut(v).scope_at(at);
    let sources = sources(app);
    let mut files = Vec::new();
    let matching = |list: &[Source], all: &mut Vec<Completion>| {
        for s in list.iter().filter(|s| s.selector.matches(scopes)) {
            all.extend(s.items.iter().cloned());
        }
    };
    let settings = &app.view(v).settings;
    if settings.bool("auto_complete_include_snippets", true)
        && (!typing || settings.bool("auto_complete_include_snippets_when_typing", true))
    {
        matching(&sources.snippets, &mut files);
    }
    matching(&sources.files, &mut files);
    let words = words(app, v, &prefix, at);
    let c = &mut app.completions;
    c.hide();
    (c.view, c.start, c.files, c.words) = (Some(v), word.start, files, words);
    ask(app, v, &prefix);
    filter(app);
}

/// Asks plugins, which may answer later.
fn ask(app: &mut App, v: ViewId, prefix: &str) {
    let request = app.next_id();
    app.completions.request = request;
    app.completions.stale = true;
    app.completions.asked = prefix.len();
    let points: Vec<usize> = app.view(v).selection.iter().map(|r| r.b).collect();
    for h in app.plugins.hosts.clone() {
        h.completions(app, v, prefix, &points, request);
    }
}

/// Completions of a plugin, which may come late. Without items it only wishes
/// something until they are there.
pub fn add(app: &mut App, request: u64, items: Option<Vec<Completion>>, wishes: Wishes) {
    if app.completions.request != request || app.completions.view.is_none() {
        return;
    }
    let c = &mut app.completions;
    if items.is_some() && std::mem::take(&mut c.stale) {
        c.given.clear();
        c.dynamic = false;
        c.answered = c.asked;
    }
    if wishes.no_words {
        c.words.clear();
    }
    if wishes.no_files {
        c.files.clear();
    }
    c.dynamic |= wishes.dynamic;
    c.given.splice(0..0, items.into_iter().flatten().map(|i| (i, wishes.ordered)));
    filter(app);
    app.redraw = true;
}

/// Matches everything against the word typed so far.
fn filter(app: &mut App) {
    let Some(v) = app.completions.view.filter(|v| app.views.contains_key(v)) else { return };
    let rope = app.rope(v);
    let at = app.view(v).selection.first().b;
    let start = app.completions.start;
    if at < start {
        return app.completions.hide();
    }
    let prefix = rope.text(start..at);
    let fuzzy = Fuzzy::new(&prefix);
    let c = &mut app.completions;
    let mut seen = HashSet::new();
    let mut shown: Vec<(i32, Shown)> = Vec::new();
    let others = c.files.iter().chain(&c.words).map(|i| (i, false));
    for (i, (item, ordered)) in c.given.iter().map(|(i, o)| (i, *o)).chain(others).enumerate() {
        let Some(found) = fuzzy.find(&item.trigger) else { continue };
        if item.trigger == prefix && item.contents == prefix || !seen.insert((&item.trigger, &item.contents))
        {
            continue;
        }
        if ordered {
            shown.push((i32::MAX - i as i32, Shown { item: item.clone(), at: found.at }));
            continue;
        }
        let exact = item.trigger.starts_with(&prefix);
        // Close words come first in the list, which breaks ties.
        let score = found.score * 16 + if exact { 200 } else { 0 } - (i as i32).min(1000) / 16;
        shown.push((score, Shown { item: item.clone(), at: found.at }));
    }
    shown.sort_by_key(|s| std::cmp::Reverse(s.0));
    shown.truncate(300);
    c.shown = shown.into_iter().map(|s| s.1).collect();
    c.selected = 0;
    tell_selected(app);
}

/// Tells plugins which of their items is selected, if it is another one.
fn tell_selected(app: &mut App) {
    let c = &mut app.completions;
    let item = c.shown.get(c.selected).map(|s| &s.item).filter(|i| i.command);
    let now = item.map(|i| i.contents.clone());
    if c.told == now {
        return;
    }
    (c.told, c.about) = (now.clone(), None);
    if let (Some(v), Some(contents)) = (c.view, now) {
        app.emit(Event::CompletionSelected(v, contents));
    }
}

/// A plugin has something to say about an item, which counts if it is still the
/// one that is selected.
pub fn describe(app: &mut App, contents: &str, html: &str) {
    let c = &mut app.completions;
    if c.told.as_deref() == Some(contents) {
        c.about = Some(html.to_owned()).filter(|h| !h.is_empty());
        app.redraw = true;
    }
}

pub fn commit(app: &mut App, v: ViewId) {
    let c = &mut app.completions;
    let Some(item) = c.shown.get(c.selected).map(|s| s.item.clone()) else { return };
    let (start, answered) = (c.start, c.answered);
    c.hide();
    let rope = app.rope(v);
    let n = app.view(v).selection.first().b.saturating_sub(start);
    let typed = rope.bytes(start..start + n);
    let ranges: Vec<std::ops::Range<usize>> = (app.view(v).selection.iter())
        .map(|r| if r.b >= n && rope.bytes(r.b - n..r.b) == typed { r.b - n..r.b } else { r.range() })
        .collect();
    if item.command {
        let (name, args) = item.contents.split_once(' ').unwrap_or((&item.contents, "null"));
        let args = remex_config::json::parse(args).unwrap_or_default();
        let kept = if item.keep_prefix { answered.min(n) } else { 0 };
        let typed = ranges.into_iter().filter(|r| r.len() > kept).map(|r| (r.start + kept..r.end, vec![]));
        app.edit(v, &typed.collect::<Vec<_>>());
        app.completions.committing = true;
        app.run_in(app.window_of(v), Some(v), name, &args);
        app.completions.committing = false;
    } else if item.plain {
        let escaped = item.contents.replace('\\', "\\\\").replace('$', "\\$");
        crate::cmd_snippet::insert(app, v, &escaped, ranges, &HashMap::new());
    } else {
        crate::cmd_snippet::insert(app, v, &item.contents, ranges, &HashMap::new());
    }
}

pub fn select(app: &mut App, by: isize) {
    let c = &mut app.completions;
    let n = c.shown.len() as isize;
    if n > 0 {
        c.selected = (c.selected as isize + by).rem_euclid(n) as usize;
    }
    tell_selected(app);
}

/// Opens, updates or closes the list after a command.
pub fn after_command(app: &mut App, v: ViewId, name: &str, modified: bool) {
    if matches!(name, "auto_complete" | "commit_completion" | "expand_snippet") || app.completions.committing
    {
        return;
    }
    let at = app.view(v).selection.first().b;
    let rope = &app.rope(v);
    // Also while there is nothing to see yet, as plugins may answer later.
    if app.completions.view == Some(v) {
        let word = m::word_before(rope, at, &app.view(v).options);
        if modified
            && matches!(name, "insert" | "left_delete")
            && word.start == app.completions.start
            && !word.is_empty()
        {
            filter(app);
            if app.completions.dynamic {
                let prefix = rope.text(word);
                ask(app, v, &prefix);
            }
        } else {
            app.completions.hide();
        }
    }
    // The answer that is on its way will be for this word, too.
    let waits = app.completions.view == Some(v) && app.completions.stale;
    if waits || app.completions.is_visible(v) || name != "insert" || !modified {
        return;
    }
    let settings = &app.view(v).settings;
    if app.view(v).is_widget() || !settings.bool("auto_complete", true) || app.macros.recording {
        return;
    }
    let before = rope.char_before(at);
    let word = before.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let scopes = app.buffer_mut(v).scope_at(at.saturating_sub(1));
    let settings = &app.view(v).settings;
    let wanted = settings.str("auto_complete_selector").unwrap_or("meta.tag, source - comment - string.quoted.double.block - string.quoted.single.block - string.unquoted.heredoc");
    let selected = Selector::new(wanted).matches(scopes);
    let triggered = settings.get("auto_complete_triggers").map_or(&[][..], Value::items).iter().any(|t| {
        t.str("selector").is_none_or(|s| Selector::new(s).matches(scopes))
            && before.is_some_and(|c| t.str("characters").is_some_and(|s| s.contains(c)))
    });
    if (word && selected) || triggered {
        let delay = settings.int("auto_complete_delay", 50).clamp(0, 5000) as u64;
        let count = app.buffer(v).change_count;
        app.after(std::time::Duration::from_millis(delay), move |app| {
            if app.views.contains_key(&v)
                && app.buffer(v).change_count == count
                && app.focused_view() == Some(v)
            {
                open(app, v, true);
                app.redraw = true;
            }
        });
    }
}
