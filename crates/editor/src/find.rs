//! Searching in buffers.

use remex_regex::{Captures, Options, Regex, Scratch};
use remex_text::Rope;
use remex_text::search::Literal;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FindFlags {
    pub regex: bool,
    pub case: bool,
    pub word: bool,
}

enum Engine {
    Literal(Literal),
    Regex(Regex),
}

/// A compiled search pattern.
pub struct Finder {
    engine: Engine,
    word: bool,
    /// Matches never contain a line break, so lines can be searched alone.
    by_line: bool,
}

const WINDOW: usize = 256 * 1024;

impl Finder {
    pub fn new(pattern: &str, flags: FindFlags) -> Result<Finder, String> {
        if pattern.is_empty() {
            return Err("empty pattern".into());
        }
        if !flags.regex && (flags.case || pattern.is_ascii()) {
            let engine = Engine::Literal(Literal::new(pattern, !flags.case));
            return Ok(Finder { engine, word: flags.word, by_line: false });
        }
        let source = if flags.regex { pattern.to_owned() } else { remex_regex::escape(pattern) };
        let options = Options { ignore_case: !flags.case, search: true, ..Options::default() };
        let re = Regex::with_options(&source, options).map_err(|e| e.to_string())?;
        let multi = ["\\n", "\n", "\\s", "[^", "(?s", "\\W", "\\D", "\\R", "\\H", "\\X", "\\x", "\\P"];
        let by_line = !multi.iter().any(|m| source.contains(m));
        Ok(Finder { engine: Engine::Regex(re), word: flags.word, by_line })
    }

    fn is_word(rope: &Rope, r: &Range<usize>) -> bool {
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !(word(rope.char_before(r.start)) && word(rope.char_at(r.start)))
            && !(word(rope.char_before(r.end)) && word(rope.char_at(r.end)))
    }

    /// Calls `f` with each match that starts in `range` until it returns
    /// `false`.
    pub fn each(&self, rope: &Rope, range: Range<usize>, f: &mut dyn FnMut(Range<usize>) -> bool) {
        let range = range.start.min(rope.len())..range.end.min(rope.len());
        let mut emit = |r: Range<usize>| (self.word && !Finder::is_word(rope, &r)) || f(r);
        let re = match &self.engine {
            Engine::Literal(l) => {
                let n = l.len();
                return l.find_iter(rope, range, &mut |at| emit(at..at + n));
            }
            Engine::Regex(re) => re,
        };
        let (mut scratch, mut caps) = (Scratch::default(), Captures::default());
        let mut start = range.start;
        let mut last: Option<Range<usize>> = None;
        while start <= range.end {
            // The window starts at a line start so that anchors work.
            let base = rope.line_start(start);
            let end = if self.by_line { rope.line_end((start + WINDOW).min(rope.len())) } else { rope.len() };
            let text = rope.bytes(base..end);
            let mut at = start - base;
            while at <= text.len() && re.find_at(&text, at, &mut scratch, &mut caps) {
                let found = base + caps.start()..base + caps.end();
                if found.start > range.end
                    || (found.start == range.end && !found.is_empty() && range.end < rope.len())
                {
                    return;
                }
                at = if caps.end() > caps.start() { caps.end() } else { next_char(&text, caps.end()) };
                // Nothing is no match of its own directly behind another match.
                if found.is_empty() && last.as_ref().is_some_and(|l| l.end == found.start) {
                    continue;
                }
                last = Some(found.clone());
                if found.end <= range.end.max(found.start) && !emit(found) {
                    return;
                }
            }
            start = end + 1;
        }
        // Lines also begin behind the last line break.
        let end = rope.len();
        let is_new = range.end == end && last.is_none_or(|l| l.end < end);
        if is_new && rope.char_before(end) == Some('\n') && re.find_at(b"", 0, &mut scratch, &mut caps) {
            emit(end..end);
        }
    }

    pub fn next(&self, rope: &Rope, range: Range<usize>) -> Option<Range<usize>> {
        let mut out = None;
        self.each(rope, range, &mut |r| {
            out = Some(r);
            false
        });
        out
    }

    /// Last match in `range`.
    pub fn prev(&self, rope: &Rope, range: Range<usize>) -> Option<Range<usize>> {
        if let (Engine::Literal(l), false) = (&self.engine, self.word) {
            return l.rfind(rope, range).map(|at| at..at + l.len());
        }
        // Look at larger and larger parts before the end.
        let mut size = WINDOW;
        loop {
            let from = range.end.saturating_sub(size).max(range.start);
            let from = if from > range.start { rope.line_start(from).max(range.start) } else { from };
            let mut out = None;
            self.each(rope, from..range.end, &mut |r| {
                if r.end <= range.end {
                    out = Some(r);
                }
                true
            });
            if out.is_some() || from == range.start {
                return out;
            }
            size *= 4;
        }
    }

    /// Matches in `range`, at most `limit`.
    pub fn all(&self, rope: &Rope, range: Range<usize>, limit: usize) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        self.each(rope, range, &mut |r| {
            out.push(r);
            out.len() < limit
        });
        out
    }

    /// What replaces a match. Groups are looked up in its line.
    pub fn replacement(&self, rope: &Rope, found: &Range<usize>, with: &str, preserve_case: bool) -> String {
        let text = match &self.engine {
            Engine::Literal(_) => with.to_owned(),
            Engine::Regex(re) => {
                let base = rope.line_start(found.start);
                let end = rope.line_end(found.end);
                let line = rope.text_lossless(base..end);
                let (mut scratch, mut caps) = (Scratch::default(), Captures::default());
                if re.match_at(
                    line.as_bytes(),
                    found.start - base,
                    found.start - base,
                    &mut scratch,
                    &mut caps,
                ) {
                    crate::snippet::expand_replacement(with, &line, &caps)
                } else {
                    with.to_owned()
                }
            }
        };
        if preserve_case { copy_case(&rope.text(found.clone()), &text) } else { text }
    }
}

fn next_char(text: &[u8], mut at: usize) -> usize {
    at += 1;
    while at < text.len() && !remex_text::metrics::is_char_start(text[at]) {
        at += 1;
    }
    at
}

/// Gives `text` the case of `model`: all upper, all lower or capitalized.
fn copy_case(model: &str, text: &str) -> String {
    let letters: Vec<char> = model.chars().filter(|c| c.is_alphabetic()).collect();
    let upper = |c: &char| c.is_uppercase();
    match letters.first() {
        None => text.to_owned(),
        Some(_) if letters.iter().all(upper) && letters.len() > 1 => text.to_uppercase(),
        Some(f) if upper(f) => {
            let mut chars = text.chars();
            chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
        }
        Some(_) if !letters.iter().any(upper) => text.to_lowercase(),
        _ => text.to_owned(),
    }
}
