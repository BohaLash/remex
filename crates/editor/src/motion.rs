//! Where cursor movements lead.

use crate::layout::cluster_len;
use crate::view::Options;
use remex_text::Rope;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Blank,
    Word,
    /// Punctuation, called separators in the settings.
    Mark,
    Line,
}

fn class(c: Option<char>, o: &Options) -> Class {
    match c {
        None | Some('\n') => Class::Line,
        Some(c) if c.is_whitespace() => Class::Blank,
        Some(c) if o.separators.contains(c) => Class::Mark,
        Some(_) => Class::Word,
    }
}

/// End of the grapheme cluster at `at`.
pub fn next_cluster(rope: &Rope, at: usize) -> usize {
    match rope.byte_at(at) {
        None => at,
        Some(b) if b < 0x80 && rope.byte_at(at + 1).is_none_or(|b| b < 0x80) => at + 1,
        Some(_) => {
            let text = rope.text_lossless(at..rope.floor_char((at + 128).min(rope.len())));
            at + cluster_len(&text).max(1)
        }
    }
}

/// Start of the grapheme cluster before `at`.
pub fn prev_cluster(rope: &Rope, at: usize) -> usize {
    match at.checked_sub(1).and_then(|p| rope.byte_at(p)) {
        None => 0,
        Some(b) if b < 0x80 && !matches!(rope.char_at(at), Some('\u{300}'..)) => at - 1,
        Some(_) => {
            // Clusters are found by walking forward from a safe distance.
            let mut p = rope.floor_char(at.saturating_sub(128)).max(rope.line_start(at));
            if p == at {
                return rope.prev_char(at);
            }
            loop {
                let next = next_cluster(rope, p);
                if next >= at {
                    return p;
                }
                p = next;
            }
        }
    }
}

pub fn next_word_end(rope: &Rope, mut at: usize, o: &Options) -> usize {
    let start = at;
    let mut skipped = false;
    // Blanks before the word, at most one line break.
    while class(rope.char_at(at), o) == Class::Blank {
        at = rope.next_char(at);
        skipped = true;
    }
    let c = class(rope.char_at(at), o);
    if c == Class::Line {
        return if at == start && !skipped { rope.next_char(at) } else { at };
    }
    while class(rope.char_at(at), o) == c {
        at = rope.next_char(at);
    }
    at
}

pub fn prev_word_start(rope: &Rope, mut at: usize, o: &Options) -> usize {
    let start = at;
    while class(rope.char_before(at), o) == Class::Blank {
        at = rope.prev_char(at);
    }
    let c = class(rope.char_before(at), o);
    if c == Class::Line {
        return if at == start { rope.prev_char(at) } else { at };
    }
    while class(rope.char_before(at), o) == c {
        at = rope.prev_char(at);
    }
    at
}

pub fn next_word_start(rope: &Rope, mut at: usize, o: &Options) -> usize {
    let c = class(rope.char_at(at), o);
    if c == Class::Line {
        return rope.next_char(at);
    }
    while class(rope.char_at(at), o) == c {
        at = rope.next_char(at);
    }
    while class(rope.char_at(at), o) == Class::Blank {
        at = rope.next_char(at);
    }
    at
}

pub fn prev_word_end(rope: &Rope, mut at: usize, o: &Options) -> usize {
    let c = class(rope.char_before(at), o);
    if c == Class::Line {
        return rope.prev_char(at);
    }
    while c != Class::Blank && class(rope.char_before(at), o) == c {
        at = rope.prev_char(at);
    }
    while class(rope.char_before(at), o) == Class::Blank {
        at = rope.prev_char(at);
    }
    at
}

/// Is there a border between parts of an identifier, as in `fooBar` or
/// `foo_bar`?
fn sub_border(before: char, at: char, after: Option<char>, o: &Options) -> bool {
    let sep = |c: char| o.sub_separators.contains(c);
    (before.is_lowercase() && at.is_uppercase())
        || (before.is_uppercase() && at.is_uppercase() && after.is_some_and(char::is_lowercase))
        || (sep(before) != sep(at))
}

pub fn next_sub_word(rope: &Rope, at: usize, o: &Options) -> usize {
    let end = next_word_end(rope, at, o);
    let mut p = at;
    while p < end && class(rope.char_at(p), o) == Class::Blank {
        p = rope.next_char(p);
    }
    let sep = |c: Option<char>| c.is_some_and(|c| o.sub_separators.contains(c));
    while p < end && sep(rope.char_at(p)) {
        p = rope.next_char(p);
    }
    p = rope.next_char(p).min(end);
    while p < end {
        let (Some(b), Some(c)) = (rope.char_before(p), rope.char_at(p)) else { break };
        if sub_border(b, c, rope.char_at(rope.next_char(p)), o) {
            return p;
        }
        p = rope.next_char(p);
    }
    end
}

pub fn prev_sub_word(rope: &Rope, at: usize, o: &Options) -> usize {
    let start = prev_word_start(rope, at, o);
    let mut p = at;
    while p > start && class(rope.char_before(p), o) == Class::Blank {
        p = rope.prev_char(p);
    }
    let sep = |c: Option<char>| c.is_some_and(|c| o.sub_separators.contains(c));
    while p > start && sep(rope.char_before(p)) {
        p = rope.prev_char(p);
    }
    p = rope.prev_char(p).max(start);
    while p > start {
        let (Some(b), Some(c)) = (rope.char_before(p), rope.char_at(p)) else { break };
        if sub_border(b, c, rope.char_at(rope.next_char(p)), o) {
            return p;
        }
        p = rope.prev_char(p);
    }
    start
}

/// The word around a position: letters, or a run of punctuation or blanks.
pub fn word_at(rope: &Rope, at: usize, o: &Options) -> Range<usize> {
    let (before, after) = (class(rope.char_before(at), o), class(rope.char_at(at), o));
    let rank = |c: Class| match c {
        Class::Word => 3,
        Class::Mark => 2,
        Class::Blank => 1,
        Class::Line => 0,
    };
    let c = if rank(after) >= rank(before) { after } else { before };
    if c == Class::Line {
        return at..at;
    }
    let (mut start, mut end) = (at, at);
    while class(rope.char_before(start), o) == c {
        start = rope.prev_char(start);
    }
    while class(rope.char_at(end), o) == c {
        end = rope.next_char(end);
    }
    start..end
}

pub fn is_word_char(c: char, o: &Options) -> bool {
    class(Some(c), o) == Class::Word
}

/// The part of the word before a position.
pub fn word_before(rope: &Rope, at: usize, o: &Options) -> Range<usize> {
    let mut start = at;
    while class(rope.char_before(start), o) == Class::Word {
        start = rope.prev_char(start);
    }
    start..at
}

/// First character of a line that is not blank.
pub fn first_non_blank(rope: &Rope, line_start: usize) -> usize {
    let mut at = line_start;
    while matches!(rope.byte_at(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    at
}

/// Width of the indentation in columns.
pub fn indent_columns(text: &str, tab: usize) -> usize {
    text.chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .fold(0, |n, c| if c == '\t' { n + tab - n % tab } else { n + 1 })
}

pub fn indent_text(columns: usize, o: &Options) -> String {
    if o.spaces {
        " ".repeat(columns)
    } else {
        "\t".repeat(columns / o.tab_size) + &" ".repeat(columns % o.tab_size)
    }
}

/// Paragraph around a position: lines between blank ones.
pub fn paragraph(rope: &Rope, at: usize) -> Range<usize> {
    let blank = |s: usize| rope.text(s..rope.line_end(s).min(s + 4096)).trim().is_empty();
    let mut start = rope.line_start(at);
    if blank(start) {
        return start..rope.line_end(at);
    }
    while start > 0 {
        let above = rope.line_start(start - 1);
        if blank(above) {
            break;
        }
        start = above;
    }
    let mut end = rope.line_end(at);
    while end < rope.len() && !blank(end + 1) {
        end = rope.line_end(end + 1);
    }
    start..end
}
