//! A compact regular expression engine for the Oniguruma dialect used by
//! Sublime Text syntax definitions, key bindings and the find panel.
//!
//! It is a backtracking matcher, because grammars rely on lookaround, atomic
//! groups and backreferences. Every program also carries the set of bytes a
//! match can start with, which lets callers skip most positions without
//! running the matcher at all.

mod class;
mod compile;
mod parse;
mod vm;

pub use class::ByteSet;
pub use vm::Scratch;

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    pub offset: usize,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at offset {}", self.message, self.offset)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// As in the find panel of Sublime Text, not as in syntaxes: `\h` is a
    /// space or tab, `\<` and `\>` are ends of words, and `[` and `&&` have no
    /// meaning in classes.
    pub search: bool,
    pub ignore_case: bool,
    pub extended: bool,
    /// `.` also matches a line feed.
    pub dot_all: bool,
    /// Look for other ways to match when a match would be empty.
    pub not_empty: bool,
}

/// Capture positions; group 0 is the whole match.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Captures {
    pub(crate) slots: Vec<usize>,
}

pub(crate) const UNSET: usize = usize::MAX;

impl Captures {
    pub fn get(&self, group: usize) -> Option<Range<usize>> {
        let (s, e) = (*self.slots.get(group * 2)?, *self.slots.get(group * 2 + 1)?);
        (s != UNSET && e != UNSET && s <= e).then_some(s..e)
    }

    pub fn len(&self) -> usize {
        self.slots.len() / 2
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn start(&self) -> usize {
        self.slots[0]
    }

    pub fn end(&self) -> usize {
        self.slots[1]
    }
}

pub struct Regex {
    pub(crate) prog: Vec<compile::Inst>,
    pub(crate) classes: Vec<class::Class>,
    /// What must follow for the ways of every `Split`.
    pub(crate) needs: Vec<[compile::Req; 2]>,
    pub(crate) choices: Vec<compile::Choice>,
    pub(crate) groups: usize,
    /// Capture slots plus loop registers.
    pub(crate) slots: usize,
    names: Vec<(String, usize)>,
    first: ByteSet,
    at_end: bool,
    pairs: compile::Pairs,
    line_start: bool,
    not_empty: bool,
    has_backrefs: bool,
}

impl Regex {
    pub fn new(pattern: &str) -> Result<Regex, Error> {
        Regex::with_options(pattern, Options::default())
    }

    pub fn with_options(pattern: &str, options: Options) -> Result<Regex, Error> {
        let ast = parse::parse(pattern, options)?;
        compile::compile(ast, options.not_empty)
    }

    /// Number of groups including the whole match.
    pub fn group_count(&self) -> usize {
        self.groups
    }

    pub fn names(&self) -> &[(String, usize)] {
        &self.names
    }

    /// Bytes that can follow the start of a match. Unless
    /// [`Regex::can_match_at_end`] is set, one of them must be present.
    pub fn first_bytes(&self) -> &ByteSet {
        &self.first
    }

    /// Whether a match can start at the very end of the text.
    pub fn can_match_at_end(&self) -> bool {
        self.at_end
    }

    /// Whether matches only start at the beginning of a line.
    pub fn is_at_line_start(&self) -> bool {
        self.line_start
    }

    /// The bytes that can come second in a match that starts with `first`, as
    /// bits for their lowest five bits. Finds out most places without a match.
    #[inline]
    pub fn second_bytes(&self, first: u8) -> u32 {
        self.pairs.after(first)
    }

    fn may_match_at(&self, text: &[u8], at: usize) -> bool {
        match text.get(at..at + 2) {
            Some(t) => self.pairs.after(t[0]) & (1 << (t[1] & 31)) != 0,
            None => true,
        }
    }

    pub fn has_backrefs(&self) -> bool {
        self.has_backrefs
    }

    /// Tries to match exactly at `at`. `anchor` is the position for `\G`.
    pub fn match_at(
        &self,
        text: &[u8],
        at: usize,
        anchor: usize,
        scratch: &mut Scratch,
        caps: &mut Captures,
    ) -> bool {
        vm::run(self, text, at, anchor, scratch, caps)
    }

    /// Finds the leftmost match starting at or after `from`.
    pub fn find_at(&self, text: &[u8], from: usize, scratch: &mut Scratch, caps: &mut Captures) -> bool {
        let mut at = from;
        while at <= text.len() {
            match text[at..].iter().position(|&b| self.first.contains(b)) {
                Some(i) => at += i,
                None if self.at_end => at = text.len(),
                None => return false,
            }
            if self.may_match_at(text, at) && self.match_at(text, at, from, scratch, caps) {
                return true;
            }
            at += 1;
            while at < text.len() && (text[at] as i8) < -0x40 {
                at += 1;
            }
        }
        false
    }

    pub fn find(&self, text: &str) -> Option<Captures> {
        let mut caps = Captures::default();
        self.find_at(text.as_bytes(), 0, &mut Scratch::default(), &mut caps).then_some(caps)
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    /// Whether the whole text matches.
    pub fn is_full_match(&self, text: &str) -> bool {
        let mut caps = Captures::default();
        self.match_at(text.as_bytes(), 0, 0, &mut Scratch::default(), &mut caps) && caps.end() == text.len()
    }
}

/// Escapes regex metacharacters.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\^$.|?*+()[]{}#-&~ \t".contains(c) {
            out.push('\\');
        }
        if c == '\n' {
            out.push_str("\\n");
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests;
