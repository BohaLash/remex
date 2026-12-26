//! Incremental syntax highlighting.
//!
//! Lines are grouped in chunks that remember the parser state at their start.
//! An edit makes one chunk dirty; parsing goes on until the state at a chunk
//! border is what it was before. Spans are kept for recently used chunks only
//! and recreated on demand, so the cost per line is a few bytes.

use crate::metadata::{Metadata, SymbolKind};
use remex_syntax::{Parser, ScopeStack, Span, State, SyntaxSet};
use remex_text::Rope;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const CHUNK: usize = 64;
/// Chunks whose spans are kept.
const KEEP: usize = 96;
/// Longer lines are not highlighted.
const MAX_LINE: usize = 64 * 1024;
/// Buffers above this size are highlighted from the visible part only.
pub const MAX_PARSED: usize = 128 << 20;

pub type LineSpans = Rc<Vec<Box<[Span]>>>;

#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    /// Relative to the chunk while stored, absolute when returned.
    pub line: usize,
    /// Byte offsets in the line.
    pub start: usize,
    pub end: usize,
    pub name: String,
    pub scope: ScopeStack,
    pub kind: SymbolKind,
}

/// Some lines that change their look together.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// Stays the same when lines before are added or removed.
    pub id: u64,
    /// Another number for every change of the text or of its spans.
    pub stamp: u64,
    pub first: usize,
    pub lines: usize,
    /// Whether the spans are up to date.
    pub known: bool,
}

fn unique() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

struct Chunk {
    id: u64,
    stamp: u64,
    lines: usize,
    /// `None` until everything before was parsed once.
    start: Option<State>,
    dirty: bool,
    /// `None` if they were not looked for with the present metadata.
    symbols: Option<Vec<Symbol>>,
    spans: Option<LineSpans>,
    used: u64,
}

impl Chunk {
    fn new(lines: usize, start: Option<State>) -> Chunk {
        let id = unique();
        Chunk { id, stamp: id, lines, start, dirty: true, symbols: None, spans: None, used: 0 }
    }
}

fn split_lines(lines: usize) -> impl Iterator<Item = Chunk> {
    let count = (lines / CHUNK).max(1);
    (0..count).map(move |i| Chunk::new(if i + 1 < count { CHUNK } else { lines - CHUNK * (count - 1) }, None))
}

pub struct Highlighter {
    set: Arc<SyntaxSet>,
    meta: Arc<Metadata>,
    pub syntax: String,
    parser: Parser,
    chunks: Vec<Chunk>,
    /// Every chunk below this one is clean.
    frontier: usize,
    /// A chunk and its first line, where the last search ended.
    cursor: (usize, usize),
    clock: u64,
    version: u64,
    finder: SymbolFinder,
    /// Spans of a huge file by the byte where their chunk starts.
    local: HashMap<usize, LineSpans>,
    /// The state that its other chunks start in.
    rest: Option<State>,
}

/// Work for another thread: parse chunks in order until states converge.
pub struct Job {
    set: Arc<SyntaxSet>,
    meta: Arc<Metadata>,
    rope: Rope,
    version: u64,
    chunk: usize,
    first_line: usize,
    start: State,
    /// Size of each following chunk, and the state it can stop at.
    chunks: Vec<(usize, Option<State>)>,
}

pub struct JobResult {
    version: u64,
    meta: Arc<Metadata>,
    chunk: usize,
    done: Vec<Parsed>,
}

struct Parsed {
    end: State,
    /// The start state, when a failed branch changed it.
    start: Option<State>,
    symbols: Vec<Symbol>,
}

/// Reads lines, mostly in order, which saves looking up where they start.
struct Lines<'a> {
    rope: &'a Rope,
    next: (usize, usize),
}

impl Lines<'_> {
    fn new(rope: &Rope, line: usize) -> Lines<'_> {
        Lines { rope, next: (line, rope.line_to_byte(line.min(rope.line_count() - 1))) }
    }

    /// Adds a line with its line break to `out`. Returns whether there is one.
    fn read(&mut self, line: usize, out: &mut Vec<u8>) -> bool {
        let rope = self.rope;
        if line >= rope.line_count() {
            return false;
        }
        let start = if self.next.0 == line { self.next.1 } else { rope.line_to_byte(line) };
        if start == rope.len() {
            return false;
        }
        let end = (rope.line_end(start) + 1).min(rope.len());
        self.next = (line + 1, end);
        if end - start > MAX_LINE {
            out.push(b'\n');
        } else {
            rope.read_into(start..end, out);
        }
        true
    }
}

#[derive(Default)]
struct SymbolFinder(HashMap<ScopeStack, Option<(usize, SymbolKind)>>);

impl SymbolFinder {
    fn collect(&mut self, meta: &Metadata, line: usize, spans: &[Span], out: &mut Vec<Symbol>) {
        let mut at = 0;
        let mut open: Option<(usize, Symbol)> = None;
        for s in spans {
            let end = s.end as usize;
            let rule = *self.0.entry(s.scopes).or_insert_with(|| meta.symbol_rule(s.scopes));
            match (&mut open, rule) {
                (Some((r, sym)), Some((rule, _))) if *r == rule => sym.end = end,
                (open, rule) => {
                    out.extend(open.take().map(|o| o.1));
                    *open = rule.map(|(r, kind)| {
                        (r, Symbol { line, start: at, end, name: String::new(), scope: s.scopes, kind })
                    });
                }
            }
            at = end;
        }
        out.extend(open.map(|o| o.1));
    }
}

fn parse_chunk(
    parser: &mut Parser,
    finder: &mut SymbolFinder,
    meta: &Metadata,
    rope: &Rope,
    first: usize,
    lines: usize,
    start: State,
    settle: bool,
) -> (Vec<Box<[Span]>>, Parsed) {
    let mut spans: Vec<Box<[Span]>> = vec![Box::default(); lines];
    let mut end = start.clone();
    let mut new_start = None;
    let mut text = Lines::new(rope, first);
    // Where the lines start in the rope.
    let mut starts = vec![0; if settle { 0 } else { lines }];
    let mut read = |i: usize, out: &mut Vec<u8>| {
        let found = text.read(i, out);
        if let Some(s) = i.checked_sub(first).and_then(|i| starts.get_mut(i)) {
            *s = text.next.1 - out.len().min(text.next.1);
        }
        found
    };
    parser.run(start, first, &mut read, &mut |i, s, state| {
        if i < first {
            // Lines before were parsed again because a branch failed.
            if i + 1 == first {
                new_start = Some(state.clone());
            }
            return true;
        }
        if i - first < lines {
            spans[i - first] = s.into();
        }
        if i - first + 1 == lines {
            end = state.clone();
        }
        i - first + 1 < lines || (settle && state.is_tentative())
    });
    let mut symbols = Vec::new();
    if !settle {
        for (i, s) in spans.iter().enumerate().filter(|(_, s)| s.len() > 1) {
            let from = symbols.len();
            finder.collect(meta, i, s, &mut symbols);
            for sym in &mut symbols[from..] {
                let name = rope.bytes(starts[i] + sym.start..starts[i] + sym.end);
                sym.name = String::from_utf8_lossy(&name).trim().to_owned();
            }
        }
        symbols.retain(|s| !s.name.is_empty());
    }
    (spans, Parsed { end, start: new_start, symbols })
}

impl Job {
    pub fn run(self, budget: Duration) -> JobResult {
        let begin = Instant::now();
        let mut parser = Parser::new(self.set.clone());
        let mut finder = SymbolFinder::default();
        let (mut line, mut state, mut done) = (self.first_line, self.start, Vec::new());
        for (i, (lines, stop)) in self.chunks.iter().enumerate() {
            if i > 0 && (stop.as_ref() == Some(&state) || begin.elapsed() > budget) {
                break;
            }
            let (_, parsed) =
                parse_chunk(&mut parser, &mut finder, &self.meta, &self.rope, line, *lines, state, false);
            state = parsed.end.clone();
            line += lines;
            done.push(parsed);
        }
        JobResult { version: self.version, meta: self.meta, chunk: self.chunk, done }
    }
}

impl Highlighter {
    pub fn new(set: Arc<SyntaxSet>, meta: Arc<Metadata>, syntax: &str, rope: &Rope) -> Highlighter {
        let parser = Parser::new(set.clone());
        let mut h = Highlighter {
            set,
            meta,
            syntax: syntax.to_owned(),
            parser,
            chunks: vec![],
            frontier: 0,
            cursor: (0, 0),
            clock: 0,
            version: 0,
            finder: SymbolFinder::default(),
            local: HashMap::new(),
            rest: None,
        };
        h.reset(rope);
        h
    }

    /// Forgets everything, for example after the text was loaded.
    pub fn reset(&mut self, rope: &Rope) {
        self.version = unique();
        self.local.clear();
        self.rest = None;
        self.cursor = (0, 0);
        self.frontier = 0;
        self.chunks = if rope.len() > MAX_PARSED { vec![] } else { split_lines(rope.line_count()).collect() };
        if let Some(c) = self.chunks.first_mut() {
            c.start = Some(self.parser.start(&self.syntax));
        }
    }

    /// Only symbols depend on it, which are found again when needed.
    pub fn set_metadata(&mut self, meta: Arc<Metadata>) {
        self.meta = meta;
        self.finder = SymbolFinder::default();
        self.chunks.iter_mut().for_each(|c| c.symbols = None);
    }

    fn is_huge(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Index and first line of the chunk with `line`.
    fn locate(&mut self, line: usize) -> (usize, usize) {
        let (mut i, mut first) = self.cursor;
        while line < first {
            i -= 1;
            first -= self.chunks[i].lines;
        }
        while i + 1 < self.chunks.len() && line >= first + self.chunks[i].lines {
            first += self.chunks[i].lines;
            i += 1;
        }
        self.cursor = (i, first);
        (i, first)
    }

    /// Follows an edit that replaced `removed` line breaks after the start of
    /// `line` by `added` others.
    pub fn edited(&mut self, line: usize, removed: usize, added: usize) {
        self.version = unique();
        self.local.clear();
        if self.is_huge() {
            self.rest = self.rest.take().filter(|_| line > 0);
            return;
        }
        let (from, first) = self.locate(line);
        let (mut to, mut total) = (from, self.chunks[from].lines);
        while first + total <= line + removed && to + 1 < self.chunks.len() {
            to += 1;
            total += self.chunks[to].lines;
        }
        let total = (total + added).saturating_sub(removed).max(1);
        let start = self.chunks[from].start.take();
        if total <= CHUNK * 2 && from == to {
            let c = &mut self.chunks[from];
            (c.lines, c.dirty, c.start, c.spans) = (total, true, start, None);
            c.stamp = unique();
        } else {
            self.chunks.splice(from..=to, split_lines(total));
            self.chunks[from].start = start;
        }
        self.frontier = self.frontier.min(from);
    }

    fn next_dirty(&mut self) -> Option<usize> {
        while self.frontier < self.chunks.len() && !self.chunks[self.frontier].dirty {
            self.frontier += 1;
        }
        (self.frontier < self.chunks.len()).then_some(self.frontier)
    }

    pub fn is_done(&mut self) -> bool {
        self.next_dirty().is_none()
    }

    /// Stores the state after chunk `i`, which may make the next one dirty.
    fn finish(&mut self, i: usize, parsed: Parsed) {
        if let Some(s) = parsed.start {
            self.chunks[i].start = Some(s);
            // The end of the chunk before looks different now.
            if i > 0 {
                self.chunks[i - 1].spans = None;
                self.chunks[i - 1].stamp = unique();
            }
        }
        self.chunks[i].dirty = false;
        self.chunks[i].stamp = unique();
        self.chunks[i].symbols = Some(parsed.symbols);
        if let Some(next) = self.chunks.get_mut(i + 1)
            && next.start.as_ref() != Some(&parsed.end)
        {
            next.start = Some(parsed.end);
            next.dirty = true;
            next.spans = None;
        }
    }

    /// Parses until `line` is up to date or the time is over. Returns whether
    /// it is up to date.
    pub fn advance(&mut self, rope: &Rope, line: usize, budget: Duration) -> bool {
        if self.is_huge() {
            return true;
        }
        let begin = Instant::now();
        let target = self.locate(line.min(rope.line_count() - 1)).0;
        while let Some(i) = self.next_dirty().filter(|i| *i <= target) {
            if begin.elapsed() > budget {
                return false;
            }
            let first = self.first_line(i);
            let start = self.chunks[i].start.clone().expect("chunks before are clean");
            let lines = self.chunks[i].lines;
            let (spans, parsed) =
                parse_chunk(&mut self.parser, &mut self.finder, &self.meta, rope, first, lines, start, false);
            let settled = !parsed.end.is_tentative();
            self.finish(i, parsed);
            if settled {
                self.keep(i, Rc::new(spans));
            }
        }
        true
    }

    fn first_line(&mut self, chunk: usize) -> usize {
        let (mut i, mut first) = self.cursor;
        while i > chunk {
            i -= 1;
            first -= self.chunks[i].lines;
        }
        while i < chunk {
            first += self.chunks[i].lines;
            i += 1;
        }
        self.cursor = (i, first);
        first
    }

    fn keep(&mut self, i: usize, spans: LineSpans) {
        self.clock += 1;
        self.chunks[i].used = self.clock;
        self.chunks[i].spans = Some(spans);
        if self.clock.is_multiple_of(KEEP as u64) {
            let old = self.clock.saturating_sub(KEEP as u64);
            self.chunks.iter_mut().filter(|c| c.used <= old).for_each(|c| c.spans = None);
        }
    }

    /// Takes work for the parts that are not up to date.
    pub fn job(&mut self, rope: &Rope) -> Option<Job> {
        let i = self.next_dirty()?;
        let start = self.chunks[i].start.clone()?;
        let first_line = self.first_line(i);
        let chunks = self.chunks[i..].iter().take(512);
        let chunks = chunks.map(|c| (c.lines, c.start.clone().filter(|_| !c.dirty))).collect();
        let (set, meta) = (self.set.clone(), self.meta.clone());
        Some(Job {
            set,
            meta,
            rope: rope.clone(),
            version: self.version,
            chunk: i,
            first_line,
            start,
            chunks,
        })
    }

    /// Returns whether anything became known by the result.
    pub fn apply(&mut self, result: JobResult) -> bool {
        if result.version != self.version {
            return false;
        }
        let mut news = false;
        for (i, parsed) in result.done.into_iter().enumerate() {
            let i = result.chunk + i;
            // What is on the screen was often parsed for a frame meanwhile.
            if !self.chunks[i].dirty {
                continue;
            }
            news = true;
            // `finish` compares with the state the chunk had before.
            self.finish(i, parsed);
            if !Arc::ptr_eq(&result.meta, &self.meta) {
                self.chunks[i].symbols = None;
            }
        }
        news
    }

    /// Spans of a line, or `None` if it was not parsed yet. A span ends at a
    /// byte offset of the line; no spans mean the scope of the whole file.
    pub fn spans(&mut self, rope: &Rope, line: usize) -> Option<(LineSpans, usize)> {
        if self.is_huge() {
            return self.local_spans(rope, line);
        }
        let (i, first) = self.locate(line);
        let c = &self.chunks[i];
        if c.dirty || i > self.frontier {
            // Old spans beat none while typing.
            return c.spans.clone().map(|s| (s, line - first)).filter(|(s, at)| *at < s.len());
        }
        if let Some(s) = c.spans.clone() {
            self.clock += 1;
            self.chunks[i].used = self.clock;
            return Some((s, line - first));
        }
        let start = c.start.clone()?;
        let lines = c.lines;
        let (spans, _) =
            parse_chunk(&mut self.parser, &mut self.finder, &self.meta, rope, first, lines, start, true);
        let spans = Rc::new(spans);
        self.keep(i, spans.clone());
        Some((spans, line - first))
    }

    /// The state in which a chunk of a huge file starts. Of all lines before it
    /// only the first is read, for syntaxes that learn something from it.
    fn local_start(&mut self, rope: &Rope, first: usize) -> State {
        let start = self.parser.start(&self.syntax);
        if first == 0 {
            return start;
        }
        if self.rest.is_none() {
            let mut lines = Lines::new(rope, 0);
            let mut end = start.clone();
            self.parser.run(start.clone(), 0, &mut |i, out| lines.read(i, out), &mut |_, _, state| {
                end = state.clone();
                false
            });
            self.rest = Some(self.parser.rest_of_file(&end).unwrap_or(start));
        }
        self.rest.clone().expect("just made")
    }

    /// In huge files parsing starts anew at every chunk.
    fn local_spans(&mut self, rope: &Rope, line: usize) -> Option<(LineSpans, usize)> {
        let first = line / CHUNK * CHUNK;
        let at = rope.line_to_byte(first);
        if let Some(s) = self.local.get(&at) {
            return Some((s.clone(), line - first));
        }
        let start = self.local_start(rope, first);
        let (spans, _) =
            parse_chunk(&mut self.parser, &mut self.finder, &self.meta, rope, first, CHUNK, start, true);
        if self.local.len() >= KEEP {
            self.local.clear();
        }
        let spans = Rc::new(spans);
        self.local.insert(at, spans.clone());
        Some((spans, line - first))
    }

    /// The parts with any of some lines, in order.
    pub fn parts(&mut self, lines: std::ops::Range<usize>) -> Vec<Part> {
        if self.is_huge() {
            let chunks = lines.start / CHUNK..lines.end.div_ceil(CHUNK);
            let part =
                |i| Part { id: i as u64, stamp: self.version, first: i * CHUNK, lines: CHUNK, known: true };
            return chunks.map(part).collect();
        }
        self.next_dirty();
        let (from, mut first) = self.locate(lines.start);
        let mut out = Vec::new();
        for (i, c) in self.chunks.iter().enumerate().skip(from) {
            if first >= lines.end {
                break;
            }
            let known = c.spans.is_some() || !c.dirty && i <= self.frontier;
            out.push(Part { id: c.id, stamp: c.stamp, first, lines: c.lines, known });
            first += c.lines;
        }
        out
    }

    /// The contexts of the syntax at a place, innermost first: their names,
    /// files, and lines and columns there.
    pub fn contexts_at(&mut self, rope: &Rope, at: usize) -> Vec<(String, String, usize, usize)> {
        let line = rope.byte_to_line(at);
        let mut first = line / CHUNK * CHUNK;
        let mut state = self.local_start(rope, first);
        if !self.is_huge() {
            self.advance(rope, line, Duration::from_secs(1));
            let (i, start) = self.locate(line);
            (state, first) = (self.chunks[i].start.clone().unwrap_or(state), start);
        }
        let read = |i: usize| rope.text(rope.line_to_byte(i)..rope.line_to_byte(i + 1));
        if first < line {
            let text = &mut |i: usize, out: &mut Vec<u8>| {
                out.extend_from_slice(read(i).as_bytes());
                true
            };
            self.parser.run(state.clone(), first, text, &mut |i, _, after| {
                state = after.clone();
                i + 1 < line
            });
        }
        let mut found = self.parser.contexts_at(state, &read(line), at - rope.line_to_byte(line));
        // At the end nothing is open any more.
        if at >= rope.len() {
            found.drain(..found.len().saturating_sub(1));
        }
        let place = |(path, name): (String, String)| {
            let (file, line, column) = self.set.place_of(&path, &name);
            let other = self.set.by_path(&path).filter(|_| path != self.syntax);
            let name = match (name.split_once('#'), other) {
                (Some((_, n)), _) => format!("anonymous context {}", n.trim_start_matches("tm")),
                (None, Some(s)) => format!("scope:{}#{name}", s.scope),
                (None, None) => name,
            };
            (name, file, line, column)
        };
        found.into_iter().map(place).collect()
    }

    pub fn root_scope(&self) -> ScopeStack {
        let scope = self.set.by_path(&self.syntax).map_or("text.plain", |s| &s.scope);
        ScopeStack::parse(scope)
    }

    /// Symbols of all parsed chunks.
    pub fn symbols(&mut self, rope: &Rope) -> Vec<Symbol> {
        let mut first = 0;
        let mut out = Vec::new();
        for c in &mut self.chunks {
            if let (None, false, Some(start)) = (&c.symbols, c.dirty, &c.start) {
                let (parser, finder, start) = (&mut self.parser, &mut self.finder, start.clone());
                let (_, p) = parse_chunk(parser, finder, &self.meta, rope, first, c.lines, start, false);
                c.symbols = Some(p.symbols);
            }
            out.extend(c.symbols.iter().flatten().map(|s| Symbol { line: s.line + first, ..s.clone() }));
            first += c.lines;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use remex_config::Packages;
    use std::path::Path;

    fn highlighter(syntax: &str, text: &str) -> (Highlighter, Rope) {
        let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core");
        let packages = Arc::new(Packages::load(None, Path::new("/nonexistent"), &core, &[]));
        let set = Arc::new(SyntaxSet::load(packages, vec![]));
        let rope = Rope::from(text);
        (Highlighter::new(set, Arc::new(Metadata::default()), syntax, &rope), rope)
    }

    fn ends(h: &mut Highlighter, rope: &Rope, line: usize) -> Vec<u32> {
        let (spans, i) = h.spans(rope, line).unwrap();
        spans[i].iter().map(|s| s.end).collect()
    }

    /// The rows look like other delimiters, but the first line has a tab.
    #[test]
    fn huge_files_remember_the_first_line() {
        for name in ["CSV", "CSV (Rainbow)"] {
            let text = format!("a\tb\n{}", "x;y,z|\tw\n".repeat(1000));
            let (mut h, mut rope) = highlighter(&format!("Packages/CSV/{name}.sublime-syntax"), &text);
            h.advance(&rope, 900, Duration::from_secs(9));
            let normal = ends(&mut h, &rope, 900);
            assert!(normal.starts_with(&[6, 7]), "{name}: {normal:?}");
            // What `reset` does with a file that is too large.
            h.chunks.clear();
            assert_eq!(ends(&mut h, &rope, 900), normal, "{name}");
            // Another first line changes all others.
            rope.replace(0..3, b"a;b");
            h.edited(0, 0, 0);
            assert!(ends(&mut h, &rope, 900).starts_with(&[1, 2]), "{name}");
        }
    }
}
