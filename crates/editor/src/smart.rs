//! Grows the selection step by step along the structure of the text: a word,
//! a call, a statement, its block, what is in the brackets around it.

use crate::app::App;
use crate::cmd_select::{Brackets, is_bracket, is_opening, tag, tag_at};
use crate::motion as m;
use crate::region::Region;
use crate::view::ViewId;
use remex_syntax::scope_names;
use remex_text::Rope;
use std::ops::Range;

/// The longest string, comment or statement that is looked at, to each side.
const LONGEST: usize = 50_000;
/// The most lines of a block.
const LINES: usize = 20_000;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Code,
    Markup,
    Prose,
}

struct Smart<'a> {
    app: &'a mut App,
    v: ViewId,
    rope: Rope,
    brackets: &'a mut Brackets,
    options: Vec<Range<usize>>,
}

/// The smallest thing around a region that is larger than it. `brackets` is
/// kept for the next region.
pub fn grow(app: &mut App, v: ViewId, r: &Region, brackets: &mut Brackets) -> Region {
    let rope = app.rope(v);
    let mut s = Smart { app, v, rope, brackets, options: Vec::new() };
    s.collect(r.range());
    let grows = |o: &Range<usize>| o.start <= r.begin() && o.end >= r.end() && o.len() > r.len();
    let best = s.options.into_iter().filter(grows).min_by_key(Range::len);
    best.map_or(*r, |o| Region::new(o.start, o.end))
}

impl Smart<'_> {
    fn collect(&mut self, r: Range<usize>) {
        self.options.push(0..self.rope.len());
        let probe = self.probe(&r);
        let kind = self.kind(probe);
        let (string, inside) = self.string(probe, &r);
        // A bracket right after the caret is meant, not the name before it.
        if r.is_empty()
            && !inside
            && self.byte(r.end).is_some_and(is_opening)
            && let Some(close) = self.closing(r.end)
        {
            return self.options.push(r.end..close + 1);
        }
        let word = if string { None } else { self.word(r.start) };
        if inside {
            return;
        }
        let around = self.around(r.clone());
        if let Some((open, close)) = around {
            self.options.extend([open + 1..close, open..close + 1]);
        }
        if kind == Kind::Markup {
            return self.markup(&r);
        }
        let area = around.map_or(0..self.rope.len(), |(open, close)| open + 1..close);
        if kind == Kind::Code {
            // A caret stands for the word or the brackets it is beside.
            let closed = r.start.checked_sub(1).filter(|_| r.is_empty()).and_then(|at| self.opening(at));
            let part = match (closed, word) {
                (Some(open), _) => Some(open..r.end),
                (None, Some(word)) if r.is_empty() => Some(word),
                _ => (!r.is_empty()).then(|| r.clone()),
            };
            self.options.extend(part.clone());
            if let Some(part) = part {
                self.chain(&part);
            }
        }
        self.groups(&r, &area);
        let statement = self.statement(&r, &area, around.map(|a| a.0));
        self.names(&r, &statement);
        if kind == Kind::Code {
            self.blocks(&r, &statement, &area);
        } else {
            let (a, b) = (m::paragraph(&self.rope, r.start), m::paragraph(&self.rope, r.end));
            let end = self.trim_end(a.start, b.end);
            self.options.push(a.start..end);
        }
        // Tags in JavaScript.
        if self.names_at(probe).iter().any(|n| n.starts_with("meta.jsx") || n.starts_with("meta.tag")) {
            self.markup(&r);
        }
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.rope.byte_at(at)
    }

    fn names_at(&mut self, at: usize) -> Vec<String> {
        let at = at.min(self.rope.len().saturating_sub(1));
        scope_names(self.app.buffer_mut(self.v).scope_at(at)).iter().map(|s| s.to_string()).collect()
    }

    /// The place that tells in what the region is. At the end of a string or
    /// comment, that is before the caret.
    fn probe(&mut self, r: &Range<usize>) -> usize {
        if r.is_empty() && r.start > self.rope.line_start(r.start) {
            let before = self.rope.prev_char(r.start);
            if is_text(&self.names_at(before)) && !is_text(&self.names_at(r.start)) {
                return before;
            }
        }
        r.start
    }

    fn kind(&mut self, at: usize) -> Kind {
        let names = self.names_at(at);
        let Some(base) = names.iter().rfind(|n| n.starts_with("source.") || n.starts_with("text.")) else {
            return Kind::Prose;
        };
        let markup = base.starts_with("text.html") || base.starts_with("text.xml");
        match base.starts_with("source.") {
            true => Kind::Code,
            false if markup && !base.contains("markdown") => Kind::Markup,
            false => Kind::Prose,
        }
    }

    fn is_code(&mut self, at: usize) -> bool {
        self.brackets.is_code(self.app, self.v, at).unwrap_or(false)
    }

    fn around(&mut self, r: Range<usize>) -> Option<(usize, usize)> {
        self.brackets.around(self.app, self.v, r).ok().flatten()
    }

    fn closing(&mut self, open: usize) -> Option<usize> {
        let pair = self.brackets.pair_of(self.app, self.v, open).ok().flatten();
        pair.filter(|p| p.0 == open).map(|p| p.1)
    }

    fn opening(&mut self, close: usize) -> Option<usize> {
        let pair = self.brackets.pair_of(self.app, self.v, close).ok().flatten();
        pair.filter(|p| p.1 == close).map(|p| p.0)
    }

    fn is_word(&self, c: Option<char>) -> bool {
        c.is_some_and(|c| m::is_word_char(c, &self.app.view(self.v).options))
    }

    fn word(&mut self, at: usize) -> Option<Range<usize>> {
        let w = m::word_at(&self.rope, at, &self.app.view(self.v).options);
        let word = self.is_word(self.rope.char_at(w.start)).then_some(w);
        self.options.extend(word.clone());
        word
    }

    /// A string or a comment: what is in it, and then all of it. Tells whether
    /// it is a string, and whether there is more of it than the region.
    fn string(&mut self, at: usize, r: &Range<usize>) -> (bool, bool) {
        let names = self.names_at(at);
        let comment = names.iter().any(|n| n.starts_with("comment."));
        if !comment && !names.iter().any(|n| is_string(n)) {
            return (false, false);
        }
        let same = |s: &mut Self, at: usize| {
            let names = s.names_at(at);
            match comment {
                true => names.iter().any(|n| n.starts_with("comment.")),
                false => names.iter().any(|n| is_string(n)),
            }
        };
        let (mut start, mut end) = (at, at);
        while start > 0 && at - start < LONGEST && same(self, self.rope.prev_char(start)) {
            let before = self.rope.prev_char(start);
            // One comment for each line, if they have a mark of their own.
            if self.byte(before) == Some(b'\n') && self.names_at(before).iter().any(|n| is_line_comment(n)) {
                break;
            }
            start = before;
        }
        while end < self.rope.len() && end - at < LONGEST && same(self, end) {
            if self.byte(end) == Some(b'\n') && self.names_at(end).iter().any(|n| is_line_comment(n)) {
                break;
            }
            end = self.rope.next_char(end);
        }
        let end = self.trim_end(start, end);
        let text = self.rope.text(start..end);
        self.options.push(start..end);
        let inner = if comment { in_comment(&text) } else { in_quotes(&text) };
        if let Some(inner) = inner {
            self.options.push(start + inner.start..start + inner.end);
        }
        let inside = is_text(&names) && start <= r.start && end >= r.end && end - start > r.len();
        (!comment && is_text(&names), inside)
    }

    fn trim_end(&self, start: usize, mut end: usize) -> usize {
        while end > start && self.byte(end - 1).is_some_and(|b| b.is_ascii_whitespace()) {
            end -= 1;
        }
        end
    }

    fn trim(&self, r: Range<usize>) -> Range<usize> {
        let end = self.trim_end(r.start, r.end);
        let mut start = r.start;
        while start < end && self.byte(start).is_some_and(|b| b.is_ascii_whitespace()) {
            start += 1;
        }
        start..end
    }

    /// A call with its name, and then all that hangs together: `a.b(c)[d].e`.
    fn chain(&mut self, r: &Range<usize>) {
        let (mut start, mut end) = (r.start, r.end);
        // A macro of Rust.
        if self.byte(end) == Some(b'!') && self.byte(end + 1).is_some_and(is_opening) {
            end += 1;
            self.options.push(start..end);
        }
        while self.byte(end).is_some_and(|b| b == b'(' || b == b'[') {
            let Some(close) = self.closing(end) else { break };
            end = close + 1;
        }
        self.options.push(start..end);
        loop {
            let link = self.link(end);
            if link > 0 && self.is_word(self.rope.char_at(end + link)) {
                end += link;
                while self.is_word(self.rope.char_at(end)) {
                    end = self.rope.next_char(end);
                }
            } else if self.byte(end).is_some_and(|b| b == b'(' || b == b'[') {
                let Some(close) = self.closing(end) else { break };
                end = close + 1;
            } else {
                break;
            }
        }
        // What begins with a bracket may be called by a name before it.
        let mut linked = self.byte(r.start).is_some_and(|b| b == b'(' || b == b'[');
        while start > 0 {
            let before = self.byte(start - 1);
            let link = [2, 1].into_iter().find(|n| start >= *n && self.link(start - n) == *n);
            if linked && self.is_word(self.rope.char_before(start)) {
                while self.is_word(self.rope.char_before(start)) {
                    start = self.rope.prev_char(start);
                }
                linked = false;
            } else if linked && before.is_some_and(|b| b == b')' || b == b']') {
                let Some(open) = self.opening(start - 1) else { break };
                start = open;
            } else if let Some(link) = link.filter(|_| !linked) {
                start -= link;
                linked = true;
            } else if !linked && self.byte(start).is_some_and(|b| b == b'(' || b == b'[') {
                linked = true;
            } else {
                break;
            }
        }
        self.options.push(start..end);
    }

    /// The length of what links names here: `.`, `::`, `->` or `?.`.
    fn link(&self, at: usize) -> usize {
        match (self.byte(at), self.byte(at + 1)) {
            (Some(b':'), Some(b':')) | (Some(b'-'), Some(b'>')) | (Some(b'?'), Some(b'.')) => 2,
            (Some(b'.'), _) => 1,
            _ => 0,
        }
    }

    /// Brackets after the region, as in `if (a) {}`, or before a block.
    fn groups(&mut self, r: &Range<usize>, area: &Range<usize>) {
        let mut end = r.end;
        while end < area.end && self.byte(end).is_some_and(|b| b.is_ascii_whitespace()) {
            end += 1;
        }
        let line = self.rope.line_end(r.end);
        // A block may begin on the line after its head.
        let last = self.rope.char_before(r.end);
        let head = last == Some(')') || self.is_word(last);
        let next = self.byte(end).filter(|b| {
            is_opening(*b) && !matches!(last, Some(',' | ';')) && (end < line || *b == b'{' && head)
        });
        if next.is_some()
            && !r.is_empty()
            && end < area.end
            && let Some(close) = self.closing(end)
        {
            self.options.push(r.start..close + 1);
        }
        let start = self.trim_end(area.start, r.start);
        if self.byte(r.start) == Some(b'{')
            && !r.is_empty()
            && start > area.start
            && self.byte(start - 1) == Some(b')')
            && let Some(open) = self.opening(start - 1)
        {
            self.options.push(open..r.end);
        }
    }

    /// From one line break or semicolon that is in no other brackets to the
    /// next. Returns it without what ends it.
    fn statement(&mut self, r: &Range<usize>, area: &Range<usize>, open: Option<usize>) -> Range<usize> {
        let round = open.is_some_and(|at| self.byte(at) == Some(b'('));
        let ends = |b: u8| b == b'\n' || b == b';' && !round;
        // Beside its end, a caret belongs to the statement before it.
        let mut from = r.start;
        if r.is_empty() && from > area.start && self.byte(from - 1).is_some_and(|b| matches!(b, b';' | b','))
        {
            from -= 1;
        }
        let low = area.start.max(from.saturating_sub(LONGEST));
        let mut start = low;
        let mut open = 0;
        for (i, b) in self.rope.bytes(low..from).iter().enumerate().rev() {
            let at = low + i;
            if is_bracket(*b) && self.is_code(at) {
                open = if is_opening(*b) { usize::max(open, 1) - 1 } else { open + 1 };
            } else if open == 0 && ends(*b) && self.separates(at) {
                start = at + 1;
                break;
            }
        }
        let ended = !r.is_empty() && self.byte(r.end - 1).is_some_and(ends) && self.separates(r.end - 1);
        let base = if r.is_empty() { from } else { r.end };
        let high = area.end.min(base + LONGEST);
        let (mut end, mut note, mut open) = (high, None, 0);
        for (i, b) in self.rope.bytes(base..high).iter().enumerate() {
            let at = base + i;
            if ended {
                break;
            }
            if is_bracket(*b) && self.is_code(at) {
                open = if is_opening(*b) { open + 1 } else { usize::max(open, 1) - 1 };
            } else if open == 0 && ends(*b) && self.separates(at) {
                end = if *b == b';' { at + 1 } else { at };
                break;
            }
            let starts = matches!(b, b'#' | b'/' | b'-' | b'%' | b'"' | b'\'' | b';');
            if open == 0 && note.is_none() && starts && self.names_at(at).iter().any(|n| is_line_comment(n)) {
                note = Some(at);
            }
        }
        // Cut off somewhere in the middle, it would be of no use.
        let cut = |at: usize, limit: usize, reached: usize| at == reached && limit != reached;
        if cut(start, area.start, low) || cut(end, area.end, high) {
            return r.clone();
        }
        let all = self.trim(start..if ended { r.end } else { end });
        self.options.push(all.clone());
        let end = note.map_or(all.end, |at| self.trim_end(all.start, at.max(all.start)));
        if end > all.start {
            self.options.push(all.start..end);
        }
        let mark = end > all.start && self.byte(end - 1).is_some_and(|b| matches!(b, b';' | b',' | b':'));
        let core = all.start..self.trim_end(all.start, end - usize::from(mark));
        self.options.push(core.clone());
        // A line with only a comment is one too.
        if core.is_empty() { all } else { core }
    }

    /// Does something new begin after this place? Not in a string or comment
    /// over several lines.
    fn separates(&mut self, at: usize) -> bool {
        let names = self.names_at(at);
        !is_text(&names) || names.iter().any(|n| is_line_comment(n)) && self.byte(at) == Some(b'\n')
    }

    /// The words before a name that is declared: `const a`, `def b(c)`.
    fn names(&mut self, r: &Range<usize>, statement: &Range<usize>) {
        if r.is_empty() || r.start <= statement.start || r.end > statement.end {
            return;
        }
        let before = self.rope.text(statement.start..r.start.min(statement.start + 200));
        let words = |c: char| c.is_alphanumeric() || matches!(c, '_' | ' ' | '\t');
        let mut end = r.end;
        while end < statement.end && self.byte(end).is_some_and(|b| b == b' ' || b == b'\t') {
            end += 1;
        }
        let next = (end < statement.end).then(|| self.byte(end)).flatten();
        let declared = match next {
            None | Some(b':' | b'{') => true,
            Some(b'=') => self.byte(end + 1) != Some(b'='),
            _ => false,
        };
        if declared && r.start - statement.start <= 200 && before.chars().all(words) {
            self.options.push(statement.start..r.end);
        }
    }

    /// Lines with all below them that are indented further: those of the
    /// statement, or the first ones that it belongs to.
    fn blocks(&mut self, r: &Range<usize>, statement: &Range<usize>, area: &Range<usize>) {
        if statement.is_empty() {
            return;
        }
        let tab = self.app.view(self.v).options.tab_size;
        let rope = self.rope.clone();
        let columns = |start: usize| {
            let first = m::first_non_blank(&rope, start);
            (first < rope.line_end(start)).then(|| m::indent_columns(&rope.text(start..first), tab))
        };
        let body = |start: usize, level: usize| {
            let (mut end, mut at) = (rope.line_end(start), rope.line_end(start));
            for _ in 0..LINES {
                if at >= area.end.min(rope.len()) {
                    break;
                }
                match columns(at + 1) {
                    Some(c) if c <= level => break,
                    Some(_) => end = rope.line_end(at + 1),
                    None => {}
                }
                at = rope.line_end(at + 1);
            }
            end.min(area.end)
        };
        let mut start = rope.line_start(statement.start);
        let Some(mut level) = columns(start).filter(|_| start >= area.start) else { return };
        let end = body(rope.line_start(statement.end), level);
        if m::first_non_blank(&rope, start) == statement.start {
            self.options.push(statement.start..self.trim_end(statement.start, end));
        }
        for _ in 0..LINES {
            if level == 0 || start == 0 || start <= area.start {
                return;
            }
            start = rope.line_start(start - 1);
            if start < area.start {
                return;
            }
            if let Some(c) = columns(start).filter(|c| *c < level) {
                level = c;
                let first = m::first_non_blank(&rope, start);
                let block = first..self.trim_end(first, body(start, level));
                let enough = block.start <= r.start && block.end >= r.end;
                self.options.push(block);
                if enough {
                    return;
                }
            }
        }
    }

    /// An attribute, a tag, what is in it, and all from tag to tag.
    fn markup(&mut self, r: &Range<usize>) {
        if let Some(t) = tag_at(&self.rope, r) {
            let blank = |b: Option<u8>| b.is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'<' | b'>'));
            let (mut start, mut end) = (r.start, r.end);
            // The name of an end tag has no meaning with its slash.
            let first = if self.byte(t.start + 1) == Some(b'/') { t.start + 2 } else { t.start + 1 };
            let quoted = |s: &Self, at: usize| s.byte(at).is_some_and(|b| b == b'"' || b == b'\'');
            while start > first && !blank(self.byte(start - 1)) {
                start -= 1;
            }
            // The value may have blanks in it.
            let mut quote = None;
            while end < t.end - 1 && (quote.is_some() || !blank(self.byte(end))) {
                if quoted(self, end) && end >= r.end {
                    quote = if quote == self.byte(end) { None } else { quote.or(self.byte(end)) };
                }
                end += 1;
            }
            if self.byte(end - 1) != Some(b'/') || end < t.end - 1 {
                self.options.push(self.rope.floor_char(start)..self.rope.floor_char(end));
            }
            self.options.push(t);
        }
        if let Some(t) = tag(&self.rope, &Region::new(r.start, r.end)) {
            self.options.push(t.range());
        }
    }
}

fn is_string(name: &str) -> bool {
    name.starts_with("string.") || name.starts_with("meta.string")
}

fn is_line_comment(name: &str) -> bool {
    name.starts_with("comment.line")
}

/// In a string or comment, and not in code that is in it.
fn is_text(names: &[String]) -> bool {
    let text = names.iter().rposition(|n| n.starts_with("string.") || n.starts_with("comment."));
    text > names.iter().rposition(|n| n.starts_with("meta.interpolation"))
}

/// What is between the quotes, also after a letter such as in `b"a"`.
fn in_quotes(text: &str) -> Option<Range<usize>> {
    let start = text.find(['"', '\'', '`']).filter(|at| *at < 4)?;
    let quote = &text[start..=start];
    let n = if text[start..].starts_with(&quote.repeat(3)) { 3 } else { 1 };
    let inner = start + n..text.len().checked_sub(n)?;
    (inner.start <= inner.end && text.ends_with(quote)).then_some(inner)
}

fn in_comment(text: &str) -> Option<Range<usize>> {
    let mark = |c: char| !c.is_alphanumeric() && !c.is_whitespace() && !matches!(c, '@' | '(' | '[' | '_');
    let start = text.len() - text.trim_start_matches(mark).len();
    let ends =
        [("/*", "*/"), ("<!--", "-->"), ("\"\"\"", "\"\"\""), ("'''", "'''"), ("{-", "-}"), ("(*", "*)")];
    let close = ends.iter().find(|e| text.starts_with(e.0)).map_or("", |e| e.1);
    let inner = text.get(start..)?;
    let inner = inner.strip_suffix(close).unwrap_or(inner);
    let blank = inner.len() - inner.trim_start().len();
    let from = start + blank;
    (!inner.trim().is_empty()).then(|| from..from + inner.trim().len())
}
