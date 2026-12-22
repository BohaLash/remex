//! The backtracking matcher.

use crate::class::{ByteSet, eq_fold, is_word};
use crate::compile::{Greed, Inst};
use crate::parse::Assert;
use crate::{Captures, Regex, UNSET};

/// Upper bound on work per match attempt; a pattern that exceeds it simply
/// does not match, so a pathological grammar cannot hang the editor.
const MAX_STEPS: u32 = 1_000_000;
const MAX_CALL_DEPTH: u32 = 100;

enum Frame {
    Branch {
        pc: usize,
        pos: usize,
    },
    Restore {
        slot: usize,
        old: usize,
    },
    /// A greedy single-character loop that can still give characters back.
    Shrink {
        pc: usize,
        min_pos: usize,
        pos: usize,
    },
    /// A lazy single-character loop that can still take `left` more.
    Grow {
        pc: usize,
        class: usize,
        pos: usize,
        left: u32,
    },
}

/// Reusable memory for match attempts.
#[derive(Default)]
pub struct Scratch {
    stack: Vec<Frame>,
    slots: Vec<usize>,
}

struct Vm<'a> {
    re: &'a Regex,
    text: &'a [u8],
    anchor: usize,
    start: usize,
    steps: u32,
    depth: u32,
    s: &'a mut Scratch,
}

/// Decodes the character at `at`; invalid bytes yield U+FFFD of length one.
#[inline]
fn decode(text: &[u8], at: usize) -> Option<(char, usize)> {
    let b = *text.get(at)?;
    if b < 0x80 { Some((b as char, 1)) } else { Some(decode_slow(text, at)) }
}

fn decode_slow(text: &[u8], at: usize) -> (char, usize) {
    let len = match text[at] {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return ('\u{FFFD}', 1),
    };
    match text.get(at..at + len).and_then(|s| std::str::from_utf8(s).ok()) {
        Some(s) => (s.chars().next().unwrap(), len),
        None => ('\u{FFFD}', 1),
    }
}

fn prev_pos(text: &[u8], at: usize) -> usize {
    let mut p = at - 1;
    while p > 0 && at - p < 4 && (text[p] as i8) < -0x40 {
        p -= 1;
    }
    p
}

fn word_at(text: &[u8], at: usize) -> bool {
    decode(text, at).is_some_and(|(c, _)| is_word(c))
}

pub fn run(re: &Regex, text: &[u8], at: usize, anchor: usize, s: &mut Scratch, caps: &mut Captures) -> bool {
    s.stack.clear();
    const FEW: usize = 12;
    if s.slots.len() < re.slots.max(FEW) {
        s.slots.resize(re.slots.max(FEW), UNSET);
    }
    // Mostly there are a few, and a fixed number of them is cleared fastest.
    match s.slots.first_chunk_mut::<FEW>() {
        Some(few) if re.slots <= FEW => *few = [UNSET; FEW],
        _ => s.slots[..re.slots].fill(UNSET),
    }
    let mut vm = Vm { re, text, anchor, start: at, steps: 0, depth: 0, s };
    let Some(end) = vm.exec(0, at, None) else { return false };
    let start = vm.start;
    caps.slots.clear();
    caps.slots.extend_from_slice(&s.slots[..re.groups * 2]);
    caps.slots[0] = start.min(end);
    caps.slots[1] = end;
    true
}

impl Vm<'_> {
    fn set(&mut self, slot: usize, value: usize) {
        self.s.stack.push(Frame::Restore { slot, old: self.s.slots[slot] });
        self.s.slots[slot] = value;
    }

    /// Discards choices made since `base` but keeps the undo log, so that an
    /// enclosing failure still restores the captures.
    fn commit(&mut self, base: usize) {
        let mut keep = base;
        for i in base..self.s.stack.len() {
            if matches!(self.s.stack[i], Frame::Restore { .. }) {
                self.s.stack.swap(keep, i);
                keep += 1;
            }
        }
        self.s.stack.truncate(keep);
    }

    /// Undoes everything since `base`.
    fn rollback(&mut self, base: usize) {
        while self.s.stack.len() > base {
            if let Some(Frame::Restore { slot, old }) = self.s.stack.pop() {
                self.s.slots[slot] = old;
            }
        }
    }

    /// Runs from `pc` until `Match` or `SubMatch`. With `must_end`, only a
    /// match ending there counts. On failure the stack is back at its
    /// original height.
    fn exec(&mut self, mut pc: usize, mut pos: usize, must_end: Option<usize>) -> Option<usize> {
        let base = self.s.stack.len();
        let re = self.re;
        let text = self.text;
        loop {
            self.steps += 1;
            if self.steps > MAX_STEPS {
                self.rollback(base);
                return None;
            }
            let ok = match &re.prog[pc] {
                Inst::Bytes(b) => {
                    // Most attempts end at the first byte.
                    let hit = text.get(pos) == Some(&b[0]) && (b.len() == 1 || text[pos..].starts_with(b));
                    if hit {
                        pos += b.len();
                    }
                    hit
                }
                Inst::Fold(c) => match decode(text, pos) {
                    Some((d, n)) if eq_fold(*c, d) => {
                        pos += n;
                        true
                    }
                    _ => false,
                },
                Inst::Set(class) => match decode(text, pos) {
                    Some((c, n)) if re.classes[*class].contains(c) => {
                        pos += n;
                        true
                    }
                    _ => false,
                },
                &Inst::RepeatSet { class, min, max, greed } => {
                    let set = &re.classes[class];
                    let limit = if greed == Greed::Lazy { min } else { max };
                    let mut n = 0;
                    let mut min_pos = pos;
                    while n < limit {
                        match text.get(pos) {
                            Some(&b) if b < 0x80 => {
                                if !set.contains_ascii(b) {
                                    break;
                                }
                                pos += 1;
                            }
                            Some(_) => {
                                let (c, len) = decode_slow(text, pos);
                                if !set.contains(c) {
                                    break;
                                }
                                pos += len;
                            }
                            None => break,
                        }
                        n += 1;
                        if n == min {
                            min_pos = pos;
                        }
                    }
                    self.steps = self.steps.saturating_add(n >> 4);
                    if n < min {
                        false
                    } else {
                        match greed {
                            Greed::Greedy if pos > min_pos => {
                                self.s.stack.push(Frame::Shrink { pc: pc + 1, min_pos, pos });
                            }
                            Greed::Lazy if max > min => {
                                self.s.stack.push(Frame::Grow { pc: pc + 1, class, pos, left: max - min });
                            }
                            _ => {}
                        }
                        true
                    }
                }
                &Inst::Split(a, b, needs) => {
                    let next = text.get(pos);
                    let fits = |n: &(ByteSet, bool)| next.map_or(n.1, |c| n.0.contains(*c));
                    let [first, second] = &re.needs[needs];
                    match (fits(first), fits(second)) {
                        (true, true) => {
                            self.s.stack.push(Frame::Branch { pc: b, pos });
                            pc = a;
                            continue;
                        }
                        (true, false) => {
                            pc = a;
                            continue;
                        }
                        (false, true) => {
                            pc = b;
                            continue;
                        }
                        (false, false) => false,
                    }
                }
                &Inst::Choose(c) => match re.choices[c].at(text.get(pos)) {
                    [first, others @ ..] => {
                        let others = others.iter().rev();
                        self.s.stack.extend(others.map(|t| Frame::Branch { pc: *t as usize, pos }));
                        pc = *first as usize;
                        continue;
                    }
                    [] => false,
                },
                &Inst::Jump(to) => {
                    pc = to;
                    continue;
                }
                &Inst::Save(slot) => {
                    self.set(slot, pos);
                    true
                }
                &Inst::EmptyCheck { slot, exit } => {
                    if self.s.slots[slot] == pos {
                        pc = exit;
                        continue;
                    }
                    true
                }
                Inst::Assert(a) => match a {
                    // Like Oniguruma, not after a line feed that ends the text.
                    Assert::LineStart => pos == 0 || (text[pos - 1] == b'\n' && pos < text.len()),
                    Assert::LineEnd => pos == text.len() || text[pos] == b'\n',
                    Assert::TextStart => pos == 0,
                    Assert::TextEnd => pos == text.len(),
                    Assert::TextEndNl => pos == text.len() || (pos + 1 == text.len() && text[pos] == b'\n'),
                    Assert::Anchor => pos == self.anchor,
                    Assert::Word | Assert::NotWord => {
                        let before = pos > 0 && word_at(text, prev_pos(text, pos));
                        (before != word_at(text, pos)) == (*a == Assert::Word)
                    }
                },
                &Inst::Backref(group, fold) => {
                    let (s, e) = (self.s.slots[group * 2], self.s.slots[group * 2 + 1]);
                    if s == UNSET || e == UNSET || s > e {
                        false
                    } else if !fold {
                        let hit = text[pos..].starts_with(&text[s..e]);
                        pos += if hit { e - s } else { 0 };
                        hit
                    } else {
                        let (mut i, mut j) = (s, pos);
                        loop {
                            if i >= e {
                                pos = j;
                                break true;
                            }
                            let (a, n) = decode(text, i).unwrap();
                            match decode(text, j) {
                                Some((b, m)) if eq_fold(a, b) => {
                                    i += n;
                                    j += m;
                                }
                                _ => break false,
                            }
                        }
                    }
                }
                &Inst::Ahead { negated, end } => {
                    let mark = self.s.stack.len();
                    let hit = self.exec(pc + 1, pos, None).is_some();
                    if hit {
                        if negated { self.rollback(mark) } else { self.commit(mark) }
                    }
                    if hit != negated {
                        pc = end;
                        continue;
                    }
                    false
                }
                &Inst::Behind { negated, min, max, end } => {
                    let mark = self.s.stack.len();
                    let mut from = Some(pos);
                    for _ in 0..min {
                        from = from.filter(|&p| p > 0).map(|p| prev_pos(text, p));
                    }
                    let mut hit = false;
                    for _ in min..=max {
                        let Some(p) = from else { break };
                        if self.exec(pc + 1, p, Some(pos)).is_some() {
                            hit = true;
                            break;
                        }
                        from = (p > 0).then(|| prev_pos(text, p));
                    }
                    if hit {
                        if negated { self.rollback(mark) } else { self.commit(mark) }
                    }
                    if hit != negated {
                        pc = end;
                        continue;
                    }
                    false
                }
                &Inst::Atomic { end } => {
                    let mark = self.s.stack.len();
                    match self.exec(pc + 1, pos, None) {
                        Some(p) => {
                            self.commit(mark);
                            pos = p;
                            pc = end;
                            continue;
                        }
                        None => false,
                    }
                }
                &Inst::Call(target) => {
                    let mark = self.s.stack.len();
                    self.depth += 1;
                    let end = if self.depth > MAX_CALL_DEPTH { None } else { self.exec(target, pos, None) };
                    self.depth -= 1;
                    match end {
                        Some(p) => {
                            self.rollback(mark);
                            pos = p;
                            true
                        }
                        None => false,
                    }
                }
                &Inst::IfGroup { group, no } => {
                    let set = self.s.slots.get(group * 2 + 1).is_some_and(|&e| e != UNSET);
                    pc = if set { pc + 1 } else { no };
                    continue;
                }
                Inst::Keep => {
                    self.start = pos;
                    true
                }
                Inst::Fail => false,
                Inst::Match => {
                    if !(re.not_empty && pos == self.start) {
                        return Some(pos);
                    }
                    false
                }
                Inst::SubMatch => {
                    if must_end.is_none_or(|e| e == pos) {
                        return Some(pos);
                    }
                    false
                }
            };
            if ok {
                pc += 1;
                continue;
            }
            // Backtrack to the most recent choice.
            loop {
                if self.s.stack.len() == base {
                    return None;
                }
                match self.s.stack.pop().unwrap() {
                    Frame::Restore { slot, old } => self.s.slots[slot] = old,
                    Frame::Branch { pc: p, pos: q } => {
                        pc = p;
                        pos = q;
                        break;
                    }
                    Frame::Shrink { pc: p, min_pos, pos: mut q } => {
                        // Skip positions where the next literal cannot match.
                        let next = match &re.prog[p] {
                            Inst::Bytes(b) => Some(b[0]),
                            _ => None,
                        };
                        let mut found = false;
                        while q > min_pos {
                            q = prev_pos(text, q);
                            self.steps += 1;
                            if next.is_none_or(|b| text[q] == b) {
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            continue;
                        }
                        if q > min_pos {
                            self.s.stack.push(Frame::Shrink { pc: p, min_pos, pos: q });
                        }
                        pc = p;
                        pos = q;
                        break;
                    }
                    Frame::Grow { pc: p, class, pos: q, left } => match decode(text, q) {
                        Some((c, n)) if re.classes[class].contains(c) => {
                            pc = p;
                            pos = q + n;
                            if left > 1 {
                                let left = if left == u32::MAX { left } else { left - 1 };
                                self.s.stack.push(Frame::Grow { pc: p, class, pos, left });
                            }
                            break;
                        }
                        _ => {}
                    },
                }
            }
        }
    }
}
