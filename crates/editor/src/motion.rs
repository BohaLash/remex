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

/// Where `move` stops, as in Sublime Text: a run of punctuation counts only if
/// no word is right beside it, and brackets always do.
pub fn stops(by: &str) -> i64 {
    use class::*;
    LINE_START
        | LINE_END
        | match by {
            "words" => WORD_START | WORD_START_WITH_PUNCTUATION | OPENING_PARENTHESIS,
            "word_ends" => WORD_END | WORD_END_WITH_PUNCTUATION | CLOSING_PARENTHESIS,
            "subwords" => WORD_START | SUB_WORD_START | PUNCTUATION_START,
            _ => WORD_END | SUB_WORD_END | PUNCTUATION_END,
        }
}

/// What `delete_word` removes: two or more blanks alone, or else a word with a
/// blank beside it.
pub fn deleted_word(rope: &Rope, at: usize, forward: bool, sub_words: bool, o: &Options) -> Range<usize> {
    let mut p = at;
    let blank = |p: usize| class(if forward { rope.char_at(p) } else { rope.char_before(p) }, o);
    while blank(p) == Class::Blank {
        p = if forward { rope.next_char(p) } else { rope.prev_char(p) };
    }
    if p.abs_diff(at) < 2 {
        let find = |by| find_class(rope, at, forward, stops(by), &o.separators, &o.sub_separators);
        p = match (forward, sub_words) {
            (true, _) if p > at && rope.byte_at(p) == Some(b'\n') => p + 1,
            (true, true) => find("subword_ends"),
            (false, true) => find("subwords"),
            (true, false) => next_word_end(rope, at, o),
            (false, false) => prev_word_start(rope, at, o),
        };
    }
    p.min(at)..p.max(at)
}

/// What a caret selects as a word: letters, or else the runs on both sides.
pub fn word_to_select(rope: &Rope, at: usize, o: &Options) -> Range<usize> {
    let (before, after) = (class(rope.char_before(at), o), class(rope.char_at(at), o));
    if before == Class::Word || after == Class::Word || before == after {
        return word_at(rope, at, o);
    }
    let (mut start, mut end) = (at, at);
    if before == Class::Line {
        start = rope.prev_char(at);
    }
    while before != Class::Line && class(rope.char_before(start), o) == before {
        start = rope.prev_char(start);
    }
    if after == Class::Line {
        end = rope.next_char(at);
    }
    while after != Class::Line && class(rope.char_at(end), o) == after {
        end = rope.next_char(end);
    }
    start..end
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

/// Flags that say what a position is.
pub mod class {
    pub const WORD_START: i64 = 1;
    pub const WORD_END: i64 = 2;
    pub const PUNCTUATION_START: i64 = 4;
    pub const PUNCTUATION_END: i64 = 8;
    pub const SUB_WORD_START: i64 = 16;
    pub const SUB_WORD_END: i64 = 32;
    pub const LINE_START: i64 = 64;
    pub const LINE_END: i64 = 128;
    pub const EMPTY_LINE: i64 = 256;
    pub const MIDDLE_WORD: i64 = 512;
    pub const WORD_START_WITH_PUNCTUATION: i64 = 1024;
    pub const WORD_END_WITH_PUNCTUATION: i64 = 2048;
    pub const OPENING_PARENTHESIS: i64 = 4096;
    pub const CLOSING_PARENTHESIS: i64 = 8192;
}

/// What a position is, as flags. Separators can be replaced.
pub fn classify(rope: &Rope, at: usize, separators: &str, sub_separators: &str) -> i64 {
    // 0 is space, 1 punctuation, and 2 a word. Outside is punctuation too, but
    // space beside of any.
    let kind = |c: Option<char>| match c {
        None => 1,
        Some(c) if c.is_whitespace() => 0,
        Some(c) if separators.contains(c) => 1,
        Some(_) => 2,
    };
    let (before, after) = (rope.char_before(at), rope.char_at(at));
    let (mut l, mut r) = (kind(before), kind(after));
    if before.is_none() && after.is_none() {
        return class::LINE_START
            | class::LINE_END
            | class::EMPTY_LINE
            | class::WORD_START_WITH_PUNCTUATION
            | class::WORD_END_WITH_PUNCTUATION;
    }
    if before.is_none() && r == 1 {
        l = 0;
    }
    if after.is_none() && l == 1 {
        r = 0;
    }
    let mut out = 0;
    let mut add = |on: bool, flag: i64| out |= if on { flag } else { 0 };
    add(l != 2 && r == 2, class::WORD_START);
    add(l == 2 && r != 2, class::WORD_END);
    add(l != 1 && r == 1, class::PUNCTUATION_START);
    add(l == 1 && r != 1, class::PUNCTUATION_END);
    add(l == 2 && r == 2, class::MIDDLE_WORD);
    add(l == 0 && r == 1, class::WORD_START_WITH_PUNCTUATION);
    add(l == 1 && r == 0, class::WORD_END_WITH_PUNCTUATION);
    let (b, a) = (before.unwrap_or(' '), after.unwrap_or(' '));
    // In `HTMLView` the second part starts at the `V`.
    let next_is_lower = || rope.char_at(rope.next_char(at)).is_some_and(char::is_lowercase);
    let hump = r == 2 && a.is_uppercase() && (l != 2 || !b.is_uppercase() || next_is_lower());
    let sub = |c: char| sub_separators.contains(c);
    let inside = l == 2 && r == 2;
    let (begins, ends) = (before.is_none() && r == 2 && !sub(a), after.is_none() && l == 2 && !sub(b));
    add(hump || begins || inside && sub(b) && !sub(a), class::SUB_WORD_START);
    add(hump || ends || inside && sub(a) && !sub(b), class::SUB_WORD_END);
    let (open, close) = ("([{", ")]}");
    let (opens, closes) = (open.contains(b) || open.contains(a), close.contains(b) || close.contains(a));
    add(opens && !closes, class::OPENING_PARENTHESIS);
    add(closes && !opens, class::CLOSING_PARENTHESIS);
    let (first, last) = (matches!(before, None | Some('\n')), matches!(after, None | Some('\n')));
    add(first, class::LINE_START);
    add(last, class::LINE_END);
    add(first && last, class::EMPTY_LINE);
    out
}

/// The next position of a class, or the end of the text.
pub fn find_class(
    rope: &Rope,
    mut at: usize,
    forward: bool,
    classes: i64,
    separators: &str,
    sub_separators: &str,
) -> usize {
    loop {
        let next = if forward { rope.next_char(at) } else { rope.prev_char(at) };
        if next == at {
            return at;
        }
        at = next;
        if classify(rope, at, separators, sub_separators) & classes != 0 {
            return at;
        }
    }
}
