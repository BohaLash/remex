//! The line parser: a stack machine driven by context matchers.

use crate::scope::{Atom, ScopeStack};
use crate::set::{Act, CaptureScopes, Context, Matcher, Pattern, SyntaxSet, substitute};
use remex_regex::{Captures, Regex, Scratch};
use std::sync::Arc;

/// Branches may only be retried this many lines back.
const MAX_REWIND: u32 = 128;
/// Prints every match to stderr; for debugging grammars.
const TRACE: bool = cfg!(feature = "trace");
/// Contexts that may be entered or left in one place without consuming text.
const MAX_IDLE: usize = 200;
/// Limits exponential retries of nested branches.
const MAX_RETRIES: u32 = 2_000;

/// A run of text with one scope stack, ending at byte `end` of the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub end: u32,
    pub scopes: ScopeStack,
}

struct Escape {
    regex: Arc<Regex>,
    captures: CaptureScopes,
    version: i64,
}

/// One level of the context stack, linked to the one below.
struct Entry {
    parent: Option<Arc<Entry>>,
    depth: usize,
    matcher: Arc<Matcher>,
    /// Scopes including this context's `meta_scope`.
    base: ScopeStack,
    /// `base` plus `meta_content_scope`.
    content: ScopeStack,
    protos: Arc<Vec<Arc<Context>>>,
    escape: Option<Arc<Escape>>,
    /// Whether this or any lower level has an escape pattern.
    escapable: bool,
}

/// Bookkeeping about empty matches at one position, to detect endless loops.
#[derive(Clone, Default)]
struct Idle {
    at: usize,
    count: usize,
    /// Contexts on the stack that pushed here, and the pattern they used.
    seen: Vec<Step>,
    /// Patterns to ignore here because they would loop.
    blocked: Vec<Step>,
}

#[derive(Clone, Copy, PartialEq)]
struct Step {
    matcher: *const Matcher,
    depth: usize,
    pattern: u16,
}

// The pointers only serve as identities and are never dereferenced.
unsafe impl Send for Step {}
unsafe impl Sync for Step {}

impl Idle {
    fn move_to(&mut self, at: usize) {
        if self.at != at {
            self.at = at;
            self.count = 0;
            self.seen.clear();
            self.blocked.clear();
        }
    }
}

/// A place the parser can return to when a branch fails.
#[derive(Clone)]
struct BranchPoint {
    /// Stack when the branch pattern matched, and which pattern that was.
    origin: Arc<Entry>,
    step: Step,
    exempt: Option<Arc<Vec<Arc<Context>>>>,
    name: Arc<str>,
    pattern: Arc<Pattern>,
    /// Alternative that is currently being tried.
    alt: usize,
    /// Stack below the branch.
    below: Arc<Entry>,
    earlier: Vec<Branch>,
    /// Output of the branch's line up to the match.
    prefix: Vec<Span>,
    caps: Captures,
    captured: Vec<String>,
    idle: Idle,
}

#[derive(Clone)]
struct Branch {
    point: Arc<BranchPoint>,
    lines_ago: u32,
}

/// Parser state between two lines. Cloning is cheap.
#[derive(Clone)]
pub struct State {
    top: Arc<Entry>,
    branches: Vec<Branch>,
}

fn same_stack(a: &Arc<Entry>, b: &Arc<Entry>) -> bool {
    let (mut a, mut b) = (a, b);
    loop {
        if Arc::ptr_eq(a, b) {
            return true;
        }
        let escapes = match (&a.escape, &b.escape) {
            (None, None) => true,
            (Some(x), Some(y)) => Arc::ptr_eq(&x.regex, &y.regex),
            _ => false,
        };
        if !escapes || a.depth != b.depth || a.content != b.content || !Arc::ptr_eq(&a.matcher, &b.matcher) {
            return false;
        }
        match (&a.parent, &b.parent) {
            (Some(x), Some(y)) => (a, b) = (x, y),
            (x, y) => return x.is_none() && y.is_none(),
        }
    }
}

impl State {
    /// Whether later lines may still change how earlier ones are parsed.
    pub fn is_tentative(&self) -> bool {
        !self.branches.is_empty()
    }

    fn end_line(&mut self) {
        for b in &mut self.branches {
            b.lines_ago += 1;
        }
        self.branches.retain(|b| b.lines_ago <= MAX_REWIND);
    }
}

impl PartialEq for State {
    /// Equal states highlight all following text alike.
    fn eq(&self, o: &State) -> bool {
        self.branches.len() == o.branches.len()
            && self.branches.iter().zip(&o.branches).all(|(a, b)| {
                a.lines_ago == b.lines_ago
                    && (Arc::ptr_eq(&a.point, &b.point)
                        || (a.point.alt == b.point.alt
                            && a.point.caps.start() == b.point.caps.start()
                            && Arc::ptr_eq(&a.point.pattern, &b.point.pattern)
                            && same_stack(&a.point.below, &b.point.below)))
            })
            && same_stack(&self.top, &o.top)
    }
}

/// Request to continue on an earlier line with another branch alternative.
struct Rewind {
    lines_ago: u32,
    state: State,
    spans: Vec<Span>,
    pos: usize,
    idle: Idle,
}

fn add(spans: &mut Vec<Span>, end: usize, scopes: ScopeStack) {
    let start = spans.last().map_or(0, |s| s.end) as usize;
    if end <= start {
        return;
    }
    match spans.last_mut() {
        Some(s) if s.scopes == scopes => s.end = end as u32,
        _ => spans.push(Span { end: end as u32, scopes }),
    }
}

/// Emits a match, nesting the scopes of overlapping captures.
fn add_match(
    spans: &mut Vec<Span>,
    caps: &Captures,
    limit: usize,
    base: ScopeStack,
    scope: &[Atom],
    captures: &CaptureScopes,
) {
    let base = base.extend(scope);
    let (start, end) = (caps.start(), caps.end().min(limit));
    if captures.is_empty() {
        return add(spans, end, base);
    }
    // Hardly any pattern has more, and this happens for every other match.
    const FEW: usize = 16;
    let (mut few, mut many) = ([(0, 0, 0); FEW], Vec::new());
    let ranges = if captures.len() <= FEW {
        &mut few[..]
    } else {
        many.resize(captures.len(), (0, 0, 0));
        &mut many[..]
    };
    let mut n = 0;
    for (k, (group, _)) in captures.iter().enumerate() {
        if let Some(r) = caps.get(*group) {
            let (s, e) = (r.start.max(start), r.end.min(end));
            if s < e {
                ranges[n] = (s, e, k);
                n += 1;
            }
        }
    }
    // Outer captures first; the sort is stable for equal ranges.
    let ranges = &mut ranges[..n];
    ranges.sort_by_key(|r| (r.0, std::cmp::Reverse(r.1)));
    nest(spans, ranges, end, base, captures);
    add(spans, end, base);
}

/// Emits captures up to `end`, and what is between them with the scopes around
/// them. Returns how many of the ranges begin before `end`.
fn nest(
    spans: &mut Vec<Span>,
    ranges: &[(usize, usize, usize)],
    end: usize,
    outer: ScopeStack,
    captures: &CaptureScopes,
) -> usize {
    let mut i = 0;
    while let Some(&(from, to, k)) = ranges.get(i).filter(|r| r.0 < end) {
        add(spans, from, outer);
        let (to, scopes) = (to.min(end), outer.extend(&captures[k].1));
        i += 1 + nest(spans, &ranges[i + 1..], to, scopes, captures);
        add(spans, to, scopes);
    }
    i
}

/// The match that enters a context. Few contexts want to know its text.
#[derive(Clone, Copy)]
enum Captured<'a> {
    Match(&'a [u8], &'a Captures),
    Text(&'a [String]),
}

impl Captured<'_> {
    fn text(self) -> Vec<String> {
        match self {
            Captured::Match(text, caps) => captured_text(text, caps),
            Captured::Text(t) => t.to_vec(),
        }
    }
}

fn captured_text(text: &[u8], caps: &Captures) -> Vec<String> {
    (0..caps.len())
        .map(|i| caps.get(i).map_or(String::new(), |r| String::from_utf8_lossy(&text[r]).into_owned()))
        .collect()
}

pub struct Parser {
    set: Arc<SyntaxSet>,
    scratch: Scratch,
    caps: Captures,
    /// Prototypes for contexts entered right now, if not the inherited ones.
    exempt: Option<Arc<Vec<Arc<Context>>>>,
    /// A place in a line, and the innermost context there.
    watched: Option<(usize, Option<Arc<Entry>>)>,
}

impl Parser {
    pub fn new(set: Arc<SyntaxSet>) -> Parser {
        Parser { set, scratch: Scratch::default(), caps: Captures::default(), exempt: None, watched: None }
    }

    /// State at the beginning of a file.
    pub fn start(&self, syntax: &str) -> State {
        let ctx = self.set.context(syntax, "main");
        let base = ScopeStack::default().extend(&ctx.meta_scope);
        let entry = Entry {
            parent: None,
            depth: 1,
            matcher: self.set.matcher(&ctx, &[], Vec::new),
            base,
            content: base.extend(&ctx.root_scope).extend(&ctx.meta_content_scope),
            protos: Arc::default(),
            escape: None,
            escapable: false,
        };
        State { top: Arc::new(entry), branches: vec![] }
    }

    /// Parses lines from `first` on. `line` adds the text of a line with its
    /// line break to a buffer, or returns that there is none. `emit` receives the result and the state after it and
    /// returns whether to go on. A failed branch makes earlier lines, which
    /// may even lie before `first`, be emitted again.
    pub fn run(
        &mut self,
        mut state: State,
        first: usize,
        line: &mut dyn FnMut(usize, &mut Vec<u8>) -> bool,
        emit: &mut dyn FnMut(usize, &[Span], &State) -> bool,
    ) {
        let mut at = first;
        let mut furthest = first;
        let mut retries = 0;
        let (mut text, mut spans) = (Vec::new(), Vec::new());
        let mut from = (0, Idle::default());
        loop {
            text.clear();
            if !line(at, &mut text) {
                return;
            }
            let start = std::mem::take(&mut from);
            // A branch taken at the very end of a line resumes with the next
            // line; Sublime does not match at the end again.
            if start.0 == text.len() && !text.is_empty() {
                state.end_line();
            } else {
                let rewind = self.line(&text, &mut state, &mut spans, start, retries < MAX_RETRIES);
                if let Some(r) = rewind.filter(|r| r.lines_ago as usize <= at) {
                    at -= r.lines_ago as usize;
                    (state, spans, from) = (r.state, r.spans, (r.pos, r.idle));
                    retries += 1;
                    continue;
                }
            }
            if !emit(at, &spans, &state) {
                return;
            }
            spans.clear();
            at += 1;
            if at > furthest {
                furthest = at;
                retries = 0;
            }
        }
    }

    /// Parses independent text at once, returning the spans of every line.
    pub fn parse_text(&mut self, syntax: &str, text: &str) -> Vec<Vec<Span>> {
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut out: Vec<Vec<Span>> = vec![vec![]; lines.len()];
        self.run(
            self.start(syntax),
            0,
            &mut |i, text| {
                text.extend_from_slice(lines.get(i).map_or(&[], |l| l.as_bytes()));
                i < lines.len()
            },
            &mut |i, spans, _| {
                out[i] = spans.to_vec();
                true
            },
        );
        out
    }

    /// The state in the context `rest-of-file`, if `state` is in it or above it.
    /// A syntax has it to tell that all that follows the first line is read
    /// alike, so that reading can begin anywhere in a very large file.
    pub fn rest_of_file(&self, state: &State) -> Option<State> {
        let mut entry = Some(&state.top);
        while let Some(e) = entry {
            if self.set.origin_of(&e.matcher).is_some_and(|(_, name)| name == "rest-of-file") {
                return Some(State { top: e.clone(), branches: vec![] });
            }
            entry = e.parent.as_ref();
        }
        None
    }

    /// Paths and names of the contexts at a place of a line, innermost first.
    /// `state` is the one before the line.
    pub fn contexts_at(&mut self, mut state: State, text: &str, at: usize) -> Vec<(String, String)> {
        self.watched = Some((at, None));
        self.line(text.as_bytes(), &mut state, &mut vec![], (0, Idle::default()), true);
        let mut entry = self.watched.take().and_then(|w| w.1);
        let mut out = Vec::new();
        while let Some(e) = entry {
            out.extend(self.set.origin_of(&e.matcher));
            entry = e.parent.clone();
        }
        out
    }

    fn enter(
        &self,
        parent: &Arc<Entry>,
        ctx: &Arc<Context>,
        base: ScopeStack,
        content: ScopeStack,
        proto: Option<&Arc<Context>>,
        captured: Captured,
    ) -> Arc<Entry> {
        let mut protos = self.exempt.as_ref().unwrap_or(&parent.protos).clone();
        if let Some(p) = proto {
            let mut list = vec![p.clone()];
            list.extend(protos.iter().cloned());
            protos = Arc::new(list);
        }
        Arc::new(Entry {
            parent: Some(parent.clone()),
            depth: parent.depth + 1,
            matcher: self.set.matcher(ctx, &protos, || captured.text()),
            base,
            content,
            protos,
            escape: None,
            escapable: parent.escapable,
        })
    }

    /// Pushes `targets` above `parent`, returning the new top.
    fn push(
        &self,
        parent: &Arc<Entry>,
        targets: &[Arc<Context>],
        p: &Pattern,
        captured: Captured,
    ) -> Arc<Entry> {
        let proto = p.with_prototype.as_ref().and_then(|w| w.get(&self.set, p).first().cloned());
        let mut top = parent.clone();
        for ctx in targets {
            let base = top.content.pop_clamped(ctx.clear_scopes).extend(&ctx.meta_scope);
            let content = base.extend(&ctx.root_scope).extend(&ctx.meta_content_scope);
            top = self.enter(&top, ctx, base, content, proto.as_ref(), captured);
        }
        top
    }

    /// Goes back to a branch and enters its next alternative. If there is none
    /// left, the branch pattern counts as not matching at that position.
    /// Returns where and how to continue.
    fn retry(&mut self, old: &BranchPoint, state: &mut State, spans: &mut Vec<Span>) -> (usize, Idle) {
        let Act::Branch { targets, .. } = &old.pattern.act else { unreachable!() };
        let mut idle = old.idle.clone();
        if old.alt + 1 < targets.get(&self.set, &old.pattern).len() {
            let next = BranchPoint { alt: old.alt + 1, ..old.clone() };
            let pos = next.caps.end();
            self.exempt = next.exempt.clone();
            self.take_branch(next, usize::MAX, state, spans);
            self.exempt = None;
            return (pos, idle);
        }
        state.top = old.origin.clone();
        state.branches = old.earlier.clone();
        spans.clone_from(&old.prefix);
        let start = old.caps.start();
        idle.move_to(start);
        idle.blocked.push(old.step);
        idle.seen.retain(|s| *s != old.step);
        (start, idle)
    }

    /// Applies one branch alternative and scopes the matched text.
    fn take_branch(&self, b: BranchPoint, limit: usize, state: &mut State, spans: &mut Vec<Span>) {
        let Act::Branch { targets, .. } = &b.pattern.act else { unreachable!() };
        let target = &targets.get(&self.set, &b.pattern)[b.alt..=b.alt];
        spans.clone_from(&b.prefix);
        let base = match_scopes(b.below.content, target);
        add_match(spans, &b.caps, limit, base, &b.pattern.scope, &b.pattern.captures);
        state.top = self.push(&b.below, target, &b.pattern, Captured::Text(&b.captured));
        state.branches = b.earlier.clone();
        state.branches.push(Branch { point: Arc::new(b), lines_ago: 0 });
    }

    fn line(
        &mut self,
        text: &[u8],
        state: &mut State,
        spans: &mut Vec<Span>,
        (mut pos, mut idle): (usize, Idle),
        can_rewind: bool,
    ) -> Option<Rewind> {
        let mut escapes: Vec<(*const Entry, Option<Captures>)> = Vec::new();
        let mut levels = Vec::new();
        let mut retries = 0;
        // Patterns such as `$` also get a chance after the line break was
        // consumed, so the end of the text is a valid position.
        while pos <= text.len() {
            if let Some((at, entry)) = &mut self.watched
                && pos <= *at
            {
                *entry = Some(state.top.clone());
            }
            // The outermost escape pattern that matches first bounds what
            // embedded syntaxes get to see.
            let mut limit = text.len();
            let mut escape_hit = None;
            if state.top.escapable {
                levels.clear();
                let mut e = Some(&state.top);
                while let Some(entry) = e {
                    if entry.escape.is_some() {
                        levels.push(entry.clone());
                    }
                    e = entry.parent.as_ref();
                }
                for entry in levels.iter().rev() {
                    let key = Arc::as_ptr(entry);
                    let cached = escapes.iter().position(|(k, _)| *k == key);
                    let fresh = cached.is_none_or(|i| escapes[i].1.as_ref().is_some_and(|c| c.start() < pos));
                    let index = cached.unwrap_or_else(|| {
                        escapes.push((key, None));
                        escapes.len() - 1
                    });
                    if fresh {
                        let mut caps = escapes[index].1.take().unwrap_or_default();
                        let re = &entry.escape.as_ref().unwrap().regex;
                        let hit = re.find_at(text, pos, &mut self.scratch, &mut caps);
                        escapes[index].1 = hit.then_some(caps);
                    }
                    if let Some(c) = &escapes[index].1
                        && (c.start() < limit || (escape_hit.is_none() && c.start() <= limit))
                    {
                        limit = c.start();
                        escape_hit = Some((entry.clone(), index));
                    }
                }
            }

            let here =
                |i| Step { matcher: Arc::as_ptr(&state.top.matcher), depth: state.top.depth, pattern: i };
            let skip = |at, i| at == idle.at && idle.blocked.contains(&here(i));
            let (scratch, caps) = (&mut self.scratch, &mut self.caps);
            let hit = state.top.matcher.find(&text[..limit], pos, scratch, caps, limit == text.len(), &skip);
            let Some(index) = hit else {
                add(spans, limit, state.top.content);
                pos = limit;
                let Some((entry, index)) = escape_hit else { break };
                let caps = escapes[index].1.take().expect("it matched");
                let below = entry.parent.clone().unwrap();
                let escape = entry.escape.as_ref().unwrap();
                let base = if escape.version >= 2 || below.parent.is_none() {
                    below.content
                } else {
                    below.parent.as_ref().unwrap().content
                };
                add_match(spans, &caps, text.len(), base, &[], &escape.captures);
                pos = pos.max(caps.end());
                state.top = below;
                self.drop_branches(state);
                escapes.clear();
                continue;
            };

            let pattern = state.top.matcher.patterns[index].0.clone();
            let caps = std::mem::take(&mut self.caps);
            let (start, end) = (caps.start(), caps.end());
            if TRACE {
                let t = String::from_utf8_lossy(&text[start..end]).into_owned();
                eprintln!(
                    "{pos}..{start} {t:?} depth {} pop {} {}",
                    state.top.depth,
                    pattern.pop,
                    pattern.describe()
                );
            }
            add(spans, start, state.top.content);

            if end == start {
                idle.move_to(start);
                let step = here(index as u16);
                // Popping back to a context that already ran here would start
                // an endless loop. If that context pushed, the pop is ignored
                // so that the pushed context can consume something. If it
                // branched, all alternatives were tried and the branch itself
                // is ignored from now on.
                let below = matches!(pattern.act, Act::None).then(|| {
                    let mut e = &state.top;
                    for _ in 0..pattern.pop {
                        e = e.parent.as_ref().unwrap_or(e);
                    }
                    (Arc::as_ptr(&e.matcher), e)
                });
                let origin = below.and_then(|(matcher, e)| {
                    let same = |s: &&Step| s.matcher == matcher && s.depth == e.depth;
                    let step = idle.seen.iter().rev().find(same)?;
                    Some((
                        *step,
                        matches!(e.matcher.patterns[step.pattern as usize].0.act, Act::Branch { .. }),
                    ))
                });
                if TRACE && origin.is_some() {
                    eprintln!("popping would loop");
                }
                match origin {
                    _ if idle.count > MAX_IDLE => {
                        // Endless pushing: step over a character.
                        pos = start + 1;
                        while pos < text.len() && (text[pos] as i8) < -0x40 {
                            pos += 1;
                        }
                        add(spans, pos.min(text.len()), state.top.content);
                        self.caps = caps;
                        continue;
                    }
                    Some((step, true)) => idle.blocked.push(step),
                    Some((_, false)) => {
                        idle.blocked.push(step);
                        self.caps = caps;
                        continue;
                    }
                    None => {}
                }
                idle.count += 1;
                if pattern.pop == 0 {
                    idle.seen.push(step);
                } else {
                    // Forget contexts that leave the stack.
                    let depth = state.top.depth.saturating_sub(pattern.pop);
                    idle.seen.retain(|s| s.depth <= depth);
                }
            }

            if let Act::Fail(name) = &pattern.act {
                let branch = state.branches.iter().rfind(|b| b.point.name == *name).cloned();
                self.caps = caps;
                if let Some(b) = branch
                    && can_rewind
                    && retries < MAX_RETRIES
                {
                    (pos, idle) = self.retry(&b.point, state, spans);
                    if b.lines_ago > 0 {
                        let (state, spans) = (state.clone(), std::mem::take(spans));
                        return Some(Rewind { lines_ago: b.lines_ago, state, spans, pos, idle });
                    }
                    retries += 1;
                    escapes.clear();
                } else if end == start {
                    // Without a place to go back to, a fail does nothing.
                    idle.blocked.push(here(index as u16));
                } else {
                    add_match(spans, &self.caps, limit, state.top.content, &pattern.scope, &pattern.captures);
                    pos = end;
                }
                continue;
            }

            // Contexts entered from a `with_prototype` rule are exempt from it.
            if let Some(owner) = state.top.matcher.prototype_of(index) {
                let mut protos = (*state.top.protos).clone();
                protos.remove(owner);
                self.exempt = Some(Arc::new(protos));
            }
            self.apply(text, state, spans, &pattern, &caps, limit, &idle, here(index as u16));
            self.exempt = None;
            self.drop_branches(state);
            pos = end;
            self.caps = caps;
        }
        state.end_line();
        None
    }

    /// Forgets branches whose contexts have all been popped.
    fn drop_branches(&self, state: &mut State) {
        let depth = state.top.depth;
        state.branches.retain(|b| b.point.below.depth < depth);
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &self,
        text: &[u8],
        state: &mut State,
        spans: &mut Vec<Span>,
        p: &Arc<Pattern>,
        caps: &Captures,
        limit: usize,
        idle: &Idle,
        step: Step,
    ) {
        let top = state.top.clone();
        let below = {
            let mut e = top.clone();
            for _ in 0..p.pop {
                match &e.parent {
                    Some(parent) => e = parent.clone(),
                    None => break,
                }
            }
            e
        };
        let emit = |spans: &mut Vec<Span>, base| add_match(spans, caps, limit, base, &p.scope, &p.captures);
        match &p.act {
            Act::None => {
                emit(spans, if p.pop > 0 { popped_scopes(&top, p.pop) } else { top.content });
                state.top = below;
            }
            Act::Push(targets) => {
                let targets = targets.get(&self.set, p);
                emit(spans, match_scopes(below.content, targets));
                state.top = self.push(&below, targets, p, Captured::Match(text, caps));
            }
            Act::Set(targets) => {
                let targets = targets.get(&self.set, p);
                let base = if p.version >= 2 {
                    match_scopes(popped_scopes(&top, p.pop), targets)
                } else {
                    targets.iter().fold(top.content, |s, c| s.extend(&c.meta_scope))
                };
                emit(spans, base);
                state.top = self.push(&below, targets, p, Captured::Match(text, caps));
            }
            Act::Embed { target, scope, escape, escape_captures } => {
                let ctx = &target.get(&self.set, p)[0];
                emit(spans, match_scopes(below.content, std::slice::from_ref(ctx)));
                let captured = Captured::Match(text, caps);
                // The escape lives on a level of its own, so that it survives
                // the embedded context replacing or popping itself.
                let scoped = below.content.extend(scope.as_deref().unwrap_or_default());
                let empty = self.set.empty_context();
                let mut wrapper = self.enter(&below, &empty, below.content, scoped, None, captured);
                let regex =
                    escape.as_ref().and_then(|e| self.set.escape(substitute(e, true, &captured.text())));
                if let Some(regex) = regex {
                    let e = Arc::get_mut(&mut wrapper).unwrap();
                    let captures = escape_captures.clone();
                    e.escape = Some(Arc::new(Escape { regex, captures, version: p.version }));
                    e.escapable = true;
                }
                let base = scoped.pop_clamped(ctx.clear_scopes).extend(&ctx.meta_scope);
                let replaced = scope.is_some() && p.version >= 2;
                let root: &[Atom] = if replaced { &[] } else { &ctx.root_scope };
                let content = base.extend(root).extend(&ctx.meta_content_scope);
                state.top = self.enter(&wrapper, ctx, base, content, None, captured);
            }
            Act::Branch { point, targets } => {
                let mut contexts = targets.get(&self.set, p).iter();
                let protos = self.exempt.as_ref().unwrap_or(&below.protos);
                let needs_text = p.with_prototype.is_some()
                    || contexts.any(|c| c.needs_captures())
                    || protos.iter().any(|c| c.needs_captures());
                let b = BranchPoint {
                    origin: top,
                    step,
                    exempt: self.exempt.clone(),
                    name: point.clone(),
                    pattern: p.clone(),
                    alt: 0,
                    below,
                    earlier: state.branches.clone(),
                    prefix: spans.clone(),
                    caps: caps.clone(),
                    captured: if needs_text { captured_text(text, caps) } else { vec![] },
                    idle: idle.clone(),
                };
                self.take_branch(b, limit, state, spans);
            }
            Act::Fail(_) => {}
        }
    }
}

/// Scopes of text that pops: the `meta_scope`s of the popped contexts apply,
/// their content scopes do not.
fn popped_scopes(top: &Arc<Entry>, _pop: usize) -> ScopeStack {
    top.base
}

/// Scopes of text that pushes `targets` onto a stack ending in `outer`.
fn match_scopes(outer: ScopeStack, targets: &[Arc<Context>]) -> ScopeStack {
    targets.iter().fold(outer, |s, c| s.pop_clamped(c.clear_scopes).extend(&c.meta_scope))
}

impl ScopeStack {
    fn pop_clamped(self, n: usize) -> ScopeStack {
        match n {
            0 => self,
            usize::MAX => ScopeStack::default(),
            n => self.pop(n),
        }
    }
}
