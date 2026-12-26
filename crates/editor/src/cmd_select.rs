//! Commands that grow the selection by meaning: brackets, tags, scopes.

use crate::app::App;
use crate::motion as m;
use crate::region::Region;
use crate::view::ViewId;
use remex_syntax::{Selector, scope_names};
use remex_text::Rope;
use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

/// How far to look for a bracket.
const REACH: usize = 1 << 20;

/// The time for a search is over.
struct Late;

type Pair = Option<(usize, usize)>;

/// Finds pairs of brackets. Those in strings and comments do not count. Text far away may have to be parsed for that, so
/// it remembers what it learned, and can go on another time.
#[derive(Default)]
pub struct Brackets {
    change_count: u64,
    syntax: String,
    /// Whether places are code, and not a string or comment.
    code: HashMap<usize, bool>,
    /// The time for something new, and when that is over. It begins with the
    /// first unknown place, so that each search gets further than the last.
    budget: Option<Duration>,
    until: Option<Instant>,
}

impl Brackets {
    /// Like `pair_at`, but returns nothing if that takes longer than `budget`.
    /// The next call for the same text continues.
    pub fn find(&mut self, app: &mut App, v: ViewId, at: usize, budget: Duration) -> Option<Pair> {
        let b = app.buffer(v);
        if self.change_count != b.change_count || self.syntax != b.syntax() {
            (self.change_count, self.syntax) = (b.change_count, b.syntax().to_owned());
            self.code.clear();
        }
        (self.budget, self.until) = (Some(budget), None);
        self.pair_at(app, v, at).ok()
    }

    fn is_code(&mut self, app: &mut App, v: ViewId, at: usize) -> Result<bool, Late> {
        if let Some(known) = self.code.get(&at) {
            return Ok(*known);
        }
        let b = app.buffer_mut(v);
        if let Some(budget) = self.budget {
            let until = *self.until.get_or_insert_with(|| Instant::now() + budget);
            let line = b.rope.byte_to_line(at);
            if Instant::now() > until || !b.highlighter.advance(&b.rope, line, Duration::ZERO) {
                return Err(Late);
            }
        }
        let names = scope_names(b.scope_at(at));
        let code = !names.iter().any(|s| s.starts_with("string.") || s.starts_with("comment."));
        self.code.insert(at, code);
        Ok(code)
    }

    /// Closest pair of brackets around `range`, which may touch them.
    fn around(&mut self, app: &mut App, v: ViewId, range: Range<usize>) -> Result<Pair, Late> {
        let rope = app.rope(v);
        let from = range.start.saturating_sub(REACH);
        let mut stack = Vec::new();
        let before = rope.bytes(from..range.start);
        for i in (0..before.len()).rev() {
            let b = before[i];
            if !is_bracket(b) || !self.is_code(app, v, from + i)? {
                continue;
            }
            match b {
                b')' => stack.push(b'('),
                b']' => stack.push(b'['),
                b'}' => stack.push(b'{'),
                _ => match stack.iter().rposition(|s| *s == b) {
                    Some(n) => stack.truncate(n),
                    None => {
                        let close = self.closing(app, v, &rope, from + i)?;
                        return Ok(close.filter(|c| *c >= range.end).map(|c| (from + i, c)));
                    }
                },
            }
        }
        Ok(None)
    }

    /// Position of the bracket that closes the one at `open`. There is none if
    /// one of another kind is in between that nothing opened, but it does not
    /// matter if one stays open.
    fn closing(&mut self, app: &mut App, v: ViewId, rope: &Rope, open: usize) -> Result<Option<usize>, Late> {
        let after = rope.bytes(open..(open + REACH).min(rope.len()));
        let mut stack = Vec::new();
        for (i, b) in after.iter().enumerate().filter(|(_, b)| is_bracket(**b)) {
            if !self.is_code(app, v, open + i)? {
                continue;
            }
            match b {
                b'(' => stack.push(b')'),
                b'[' => stack.push(b']'),
                b'{' => stack.push(b'}'),
                _ => match stack.iter().rposition(|s| s == b) {
                    Some(0) => return Ok(Some(open + i)),
                    Some(n) => stack.truncate(n),
                    None => break,
                },
            }
        }
        Ok(None)
    }

    /// The same in the other direction.
    fn opening(
        &mut self,
        app: &mut App,
        v: ViewId,
        rope: &Rope,
        close: usize,
    ) -> Result<Option<usize>, Late> {
        let from = close.saturating_sub(REACH);
        let before = rope.bytes(from..close + 1);
        let mut stack = Vec::new();
        for (i, b) in before.iter().enumerate().rev().filter(|(_, b)| is_bracket(**b)) {
            if !self.is_code(app, v, from + i)? {
                continue;
            }
            match b {
                b')' => stack.push(b'('),
                b']' => stack.push(b'['),
                b'}' => stack.push(b'{'),
                _ => match stack.iter().rposition(|s| s == b) {
                    Some(0) => return Ok(Some(from + i)),
                    Some(n) => stack.truncate(n),
                    None => break,
                },
            }
        }
        Ok(None)
    }

    /// The pair that has a bracket at this place.
    fn pair_of(&mut self, app: &mut App, v: ViewId, at: usize) -> Result<Pair, Late> {
        let rope = app.rope(v);
        let Some(b) = rope.byte_at(at).filter(|b| is_bracket(*b)) else { return Ok(None) };
        if !self.is_code(app, v, at)? {
            return Ok(None);
        }
        Ok(match is_opening(b) {
            true => self.closing(app, v, &rope, at)?.map(|close| (at, close)),
            false => self.opening(app, v, &rope, at)?.map(|open| (open, at)),
        })
    }

    /// The pair with a bracket right next to a cursor, or else around it.
    fn pair_at(&mut self, app: &mut App, v: ViewId, at: usize) -> Result<Pair, Late> {
        let rope = app.rope(v);
        // One that opens after the cursor counts first, then one that closes
        // before it.
        let after = Some(at);
        let before = at.checked_sub(1);
        for (p, opens) in [(after, true), (before, false), (after, false), (before, true)] {
            let bracket = p.and_then(|p| rope.byte_at(p)).filter(|b| is_bracket(*b));
            let (Some(p), Some(b)) = (p, bracket) else { continue };
            if is_opening(b) == opens && self.is_code(app, v, p)? {
                return self.pair_of(app, v, p);
            }
        }
        self.around(app, v, at..at)
    }
}

fn is_opening(b: u8) -> bool {
    matches!(b, b'(' | b'[' | b'{')
}

fn is_bracket(b: u8) -> bool {
    is_opening(b) || matches!(b, b')' | b']' | b'}')
}

pub fn brackets_around(app: &mut App, v: ViewId, range: Range<usize>) -> Pair {
    Brackets::default().around(app, v, range).ok().flatten()
}

/// The text around a place that has all of its scopes.
pub fn scope_range(app: &mut App, v: ViewId, at: usize) -> Range<usize> {
    let rope = app.rope(v);
    let scopes = app.buffer_mut(v).scope_at(at);
    let (first, last) = (rope.byte_to_line(at).saturating_sub(200), rope.byte_to_line(at) + 200);
    let last = last.min(rope.line_count() - 1);
    let start = rope.line_to_byte(first);
    let depth = scope_names(scopes).len();
    let inside = |s: remex_syntax::ScopeStack| scope_names(s).get(..depth) == Some(&scope_names(scopes)[..]);
    let (mut from, mut found) = (start, at..at);
    for (end, s) in app.buffer_mut(v).scopes_in(start..rope.line_end(rope.line_to_byte(last))) {
        if !inside(s) {
            if from > at {
                break;
            }
            found = end..end;
        } else {
            found = (if found.is_empty() { from } else { found.start })..end;
        }
        from = end;
        if !inside(s) && from > at {
            break;
        }
    }
    found
}

/// The same for places where a selector matches.
pub fn matching_range(app: &mut App, v: ViewId, at: usize, selector: &Selector) -> Range<usize> {
    let rope = app.rope(v);
    let last = (rope.byte_to_line(at) + 200).min(rope.line_count() - 1);
    let start = rope.line_to_byte(rope.byte_to_line(at).saturating_sub(200));
    let (mut from, mut found) = (start, start);
    for (end, s) in app.buffer_mut(v).scopes_in(start..rope.line_end(rope.line_to_byte(last))) {
        if !selector.matches(s) {
            if from > at || (from..end).contains(&at) {
                return found.min(at)..from.max(at);
            }
            found = end;
        }
        from = end;
    }
    found.min(at)..from.max(at)
}

pub fn pair_at(app: &mut App, v: ViewId, at: usize) -> Pair {
    Brackets::default().pair_at(app, v, at).ok().flatten()
}

fn pair_of(app: &mut App, v: ViewId, at: usize) -> Pair {
    Brackets::default().pair_of(app, v, at).ok().flatten()
}

pub fn to_bracket(app: &mut App, v: ViewId, extend: bool) {
    let mut out = Vec::new();
    for r in app.view(v).selection.clone().iter() {
        // Stays inside of the brackets if it was inside before.
        let to = match pair_at(app, v, r.b) {
            Some((open, close)) if r.b == close => open + 1,
            Some((open, close)) if r.b == close + 1 => open,
            Some((open, close)) if r.b == open => close + 1,
            Some((_, close)) => close,
            None => r.b,
        };
        out.push(Region::new(if extend { r.a } else { to }, to));
    }
    app.select(v, out);
}

pub fn expand(app: &mut App, v: ViewId, to: &str) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let mut out = Vec::new();
    for r in s.iter() {
        out.push(match to {
            // The line break is included, so repeating takes one more line.
            "line" => Region::new(rope.line_start(r.begin()), (rope.line_end(r.end()) + 1).min(rope.len())),
            "line_prev" => {
                let start = rope.line_start(r.begin());
                let start = if r.is_empty() { start } else { rope.line_start(start.saturating_sub(1)) };
                Region::new(
                    (rope.line_end(r.end().max(1) - usize::from(!r.is_empty())) + 1).min(rope.len()),
                    start,
                )
            }
            // This one stays if it ends with a line.
            "line_strict" => {
                let end = r.end().max(r.begin() + 1).min(rope.len());
                Region::new(
                    rope.line_start(r.begin()),
                    (rope.line_end(end.saturating_sub(1)) + 1).min(rope.len()),
                )
            }
            "word" => {
                let o = &app.view(v).options;
                let end = m::word_to_select(&rope, r.end(), o).end;
                Region::new(m::word_to_select(&rope, r.begin(), o).start, end)
            }
            "brackets" => brackets(app, v, r),
            "scope" => scope(app, v, r),
            "indentation" => indentation(app, v, &rope, r),
            "tag" => tag(&rope, r).unwrap_or(*r),
            "smart" => smart(app, v, &rope, r),
            _ => *r,
        });
    }
    app.select(v, out);
}

/// Selects the lines with text around each region. From a comment only lines
/// that begin with the same mark.
pub fn to_paragraph(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let mut out = Vec::new();
    for r in app.view(v).selection.to_vec() {
        let (mut start, mut end) = (rope.line_start(r.begin()), rope.line_end(r.end()));
        let line = |start: usize| rope.text(start..rope.line_end(start).min(start + 4096));
        let first = line(start);
        if first.trim().is_empty() && rope.line_end(start) == end {
            out.push(Region::new(start, (end + 1).min(rope.len())));
            continue;
        }
        let blank = first.len() - first.trim_start().len();
        let scopes = app.buffer_mut(v).scope_at(start + blank);
        let marks = app.prefs.metadata.comments(scopes).line;
        let mark = marks.iter().find(|m| first[blank..].starts_with(m.0.trim_end()));
        let mark = mark.map_or("", |m| &first[..blank + m.0.trim_end().len()]);
        let belongs = |at: usize| {
            let text = line(at);
            !text.trim().is_empty() && text.starts_with(mark)
        };
        while start > 0 && !first.trim().is_empty() && belongs(rope.line_start(start - 1)) {
            start = rope.line_start(start - 1);
        }
        while end < rope.len() && belongs(end + 1) {
            end = rope.line_end(end + 1);
        }
        out.push(Region::new(start, (end + 1).min(rope.len())));
    }
    app.select(v, out);
}

/// Inside of the brackets first, then including them.
fn brackets(app: &mut App, v: ViewId, r: &Region) -> Region {
    // Beside a bracket that pair counts, not the one around both.
    if r.is_empty() {
        let rope = app.rope(v);
        let before = r.b.checked_sub(1).and_then(|at| rope.byte_at(at)).is_some_and(is_opening);
        if before && rope.byte_at(r.b).is_some_and(|b| is_bracket(b) && !is_opening(b)) {
            return Region::new(r.b - 1, r.b + 1);
        }
        return pair_at(app, v, r.b).map_or(*r, |(open, close)| Region::new(open + 1, close));
    }
    let Region { a, b, .. } = Region::new(r.begin(), r.end());
    let byte = |at: usize| app.rope(v).byte_at(at).unwrap_or(0);
    if is_opening(byte(a)) && matches!(byte(b - 1), b')' | b']' | b'}') {
        // From one bracket to another: all of the pair before them, or around
        // them, or else the line.
        let rope = app.rope(v);
        let from = a.saturating_sub(REACH);
        let near = rope.bytes(from..a).iter().rposition(|b| b"([{)]}".contains(b)).map(|i| from + i);
        let around = brackets_around(app, v, a..a);
        let before = near.and_then(|at| pair_of(app, v, at));
        let pair = around.and(before).or(around);
        let (start, end) = match pair {
            Some((open, close)) => (open, close + 1),
            None => (rope.line_start(a), rope.line_end(b)),
        };
        return Region::new(start.min(a), end.max(b));
    }
    // A bracket at the edge of the selection counts as inside.
    let first = pair_of(app, v, a).filter(|p| p.0 == a && p.1 + 1 >= b);
    let last = b.checked_sub(1).and_then(|at| pair_of(app, v, at)).filter(|p| p.1 + 1 == b && p.0 <= a);
    let mut pair = first.or(last);
    let mut from = a;
    while pair.is_none() {
        match brackets_around(app, v, from..from) {
            Some((open, close)) if close < b => from = open,
            None => return *r,
            around => pair = around,
        }
    }
    match pair {
        Some((open, close)) if a == open + 1 && b == close => Region::new(open, close + 1),
        Some((open, close)) => Region::new(open + 1, close),
        None => *r,
    }
}

/// The scopes on both sides, or what is in brackets around it if that is less.
fn scope(app: &mut App, v: ViewId, r: &Region) -> Region {
    let rope = app.rope(v);
    let mut extent = |at: usize| if at < rope.len() { scope_range(app, v, at) } else { 0..rope.len() };
    let mut found = extent(r.end());
    let before = if r.begin() > 0 { rope.prev_char(r.begin()) } else { 0 };
    if !r.is_empty() {
        let before = extent(before);
        found = found.start.min(before.start).min(r.begin())..found.end.max(before.end).max(r.end());
    }
    let found = Region::new(found.start, found.end);
    let mut in_words = |at: usize| {
        let names = scope_names(app.buffer_mut(v).scope_at(at));
        names.iter().any(|s| s.starts_with("string.") || s.starts_with("comment."))
    };
    if in_words(before) && in_words(r.end()) {
        return found;
    }
    let mut inside = brackets(app, v, r);
    if inside.is_empty() && inside.a > 0 {
        inside = Region::new(inside.a - 1, inside.b + 1);
    }
    let same = inside == *r || inside.is_empty() || inside.a == r.a && inside.b == r.b;
    if !same && (inside.len() <= found.len() || found.len() <= r.len()) { inside } else { found }
}

fn indentation(app: &App, v: ViewId, rope: &Rope, r: &Region) -> Region {
    let tab = app.view(v).options.tab_size;
    let columns = |start: usize| {
        let text = rope.text(start..rope.line_end(start).min(start + 4096));
        (!text.trim().is_empty()).then(|| m::indent_columns(&text, tab))
    };
    let first = rope.line_start(r.begin());
    let level = columns(first).unwrap_or(0);
    if level == 0 {
        return *r;
    }
    let grow = |level: usize| {
        let (mut start, mut end) = (first, rope.line_end(r.end()));
        while start > 0 && columns(rope.line_start(start - 1)).is_none_or(|c| c >= level) {
            start = rope.line_start(start - 1);
        }
        let mut at = end;
        while at < rope.len() && columns(at + 1).is_none_or(|c| c >= level) {
            at = rope.line_end(at + 1);
            // Empty lines at the end stay out.
            if columns(rope.line_start(at)).is_some() {
                end = at;
            }
        }
        Region::new(start, (end + 1).min(rope.len()))
    };
    let out = grow(level);
    if out.range() == r.range() && level > 0 { grow(level.saturating_sub(tab)) } else { out }
}

/// Word, then quotes or brackets, then the lines, then everything.
fn smart(app: &mut App, v: ViewId, rope: &Rope, r: &Region) -> Region {
    let mut options: Vec<Range<usize>> = Vec::new();
    // Brackets that start or end here: a call, after its name.
    if rope.byte_at(r.end()).is_some_and(is_opening)
        && let Some((open, close)) = brackets_around(app, v, r.end() + 1..r.end() + 1)
        && open == r.end()
    {
        let pair = Region::new(r.begin(), close + 1);
        if r.is_empty() {
            return pair;
        }
        options.push(pair.range());
    }
    if r.begin() > 0
        && rope.byte_at(r.begin() - 1).is_some_and(|b| is_bracket(b) && !is_opening(b))
        && let Some((open, close)) = brackets_around(app, v, r.begin() - 1..r.begin() - 1)
        && close + 1 == r.begin()
    {
        options.push(open..r.end());
    }
    let w = m::word_at(rope, r.b, &app.view(v).options);
    if rope.char_at(w.start).is_some_and(|c| m::is_word_char(c, &app.view(v).options)) {
        options.push(w);
    }
    if let Some((open, close)) = brackets_around(app, v, r.range()) {
        options.extend([open + 1..close, open..close + 1]);
    }
    let string = Selector::new("string");
    let b = app.buffer_mut(v);
    let probe = r.begin().min(rope.len().saturating_sub(1));
    if string.matches(b.scope_at(probe)) {
        let (mut start, mut end) = (probe, probe);
        while start > 0 && probe - start < 10_000 && string.matches(b.scope_at(start - 1)) {
            start = rope.prev_char(start);
        }
        while end < rope.len() && end - probe < 10_000 && string.matches(b.scope_at(end)) {
            end = rope.next_char(end);
        }
        let quote = |at: usize| matches!(rope.byte_at(at), Some(b'"' | b'\'' | b'`'));
        if quote(start) && end > start + 1 && quote(end - 1) {
            options.push(start + 1..end - 1);
        }
        options.push(start..end);
    }
    let line = rope.line_start(r.begin());
    options.push(m::first_non_blank(rope, line)..rope.line_end(r.end()));
    options.push(line..(rope.line_end(r.end()) + 1).min(rope.len()));
    let p = (m::paragraph(rope, r.begin()), m::paragraph(rope, r.end()));
    options.push(p.0.start..p.1.end);
    options.push(0..rope.len());
    let grows = |o: &Range<usize>| o.start <= r.begin() && o.end >= r.end() && o.len() > r.len();
    options.into_iter().filter(grows).min_by_key(Range::len).map_or(*r, |o| Region::new(o.start, o.end))
}

#[derive(Debug, PartialEq)]
struct Tag {
    range: Range<usize>,
    name: String,
    closing: bool,
    alone: bool,
}

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track",
    "wbr",
];

/// All tags in a piece of markup. `base` is added to their positions.
fn tags(text: &str, base: usize) -> Vec<Tag> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = memchr::memchr(b'<', &b[i..]).map(|n| n + i) {
        if b[at..].starts_with(b"<!--") {
            i = text[at..].find("-->").map_or(b.len(), |n| at + n + 3);
            continue;
        }
        let closing = b.get(at + 1) == Some(&b'/');
        let start = at + 1 + usize::from(closing);
        let len = b[start..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b':' | b'-' | b'_' | b'.'))
            .count();
        if len == 0 {
            i = at + 1;
            continue;
        }
        let (mut j, mut quote) = (start + len, 0);
        while j < b.len() && (quote != 0 || b[j] != b'>') {
            match b[j] {
                q @ (b'"' | b'\'') if quote == 0 => quote = q,
                q if q == quote => quote = 0,
                _ => {}
            }
            j += 1;
        }
        if j >= b.len() {
            break;
        }
        let name = text[start..start + len].to_owned();
        let alone = b[j - 1] == b'/' || VOID.contains(&name.to_ascii_lowercase().as_str());
        out.push(Tag { range: base + at..base + j + 1, name, closing, alone });
        i = j + 1;
    }
    out
}

fn around(rope: &Rope, at: Range<usize>) -> (String, usize) {
    let start = rope.floor_char(at.start.saturating_sub(REACH));
    (rope.text_lossless(start..rope.floor_char((at.end + REACH).min(rope.len()))), start)
}

fn tag(rope: &Rope, r: &Region) -> Option<Region> {
    let (text, base) = around(rope, r.range());
    let mut open: Vec<Tag> = Vec::new();
    for t in tags(&text, base) {
        if t.alone {
            continue;
        }
        if !t.closing {
            open.push(t);
            continue;
        }
        let Some(i) = open.iter().rposition(|o| o.name.eq_ignore_ascii_case(&t.name)) else { continue };
        let o = open.swap_remove(i);
        open.truncate(i);
        for range in [o.range.end..t.range.start, o.range.start..t.range.end] {
            if range.start <= r.begin() && range.end >= r.end() && range.len() > r.len() {
                return Some(Region::new(range.start, range.end));
            }
        }
    }
    None
}

/// Closes the innermost open tag before each cursor.
/// Inserts the end tag that is missing here. With `slash`, a `<` is there
/// already and the user typed the slash.
pub fn close_tag(app: &mut App, v: ViewId, slash: bool) {
    let rope = app.rope(v);
    crate::cmd_text::replace_selection(app, v, |_, r| {
        let start = rope.floor_char(r.begin().saturating_sub(REACH));
        let mut open: Vec<String> = Vec::new();
        let end = if slash { r.begin().saturating_sub(1) } else { r.begin() };
        for t in tags(&rope.text_lossless(start..end.max(start)), start).into_iter().filter(|t| !t.alone) {
            if !t.closing {
                open.push(t.name);
            } else if let Some(i) = open.iter().rposition(|o| *o == t.name) {
                open.truncate(i);
            }
        }
        match open.last() {
            Some(name) if slash => format!("/{name}>").into_bytes(),
            Some(name) => format!("</{name}>").into_bytes(),
            None if slash => b"/".to_vec(),
            None => vec![],
        }
    });
}
