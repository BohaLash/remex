//! Syntax tree to matcher program.

use crate::class::{ByteSet, Class, Item, fold_variants};
use crate::parse::{Assert, Ast, BackrefTo, CallTo, Parsed};
use crate::{Error, Options, Regex};

const MAX_PROGRAM: usize = 200_000;
const MAX_LOOKBEHIND: u32 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Greed {
    Greedy,
    Lazy,
    Possessive,
}

#[derive(Clone, Debug)]
pub enum Inst {
    Bytes(Box<[u8]>),
    Fold(char),
    Set(usize),
    RepeatSet {
        class: usize,
        min: u32,
        max: u32,
        greed: Greed,
    },
    /// Continue at `.0`, on failure at `.1`. What each of them needs is in
    /// `needs[.2]`.
    Split(usize, usize, usize),
    /// Continue at the first alternative that fits, on failure at the next.
    Choose(usize),
    Jump(usize),
    Save(usize),
    /// Leaves a loop whose last round matched nothing.
    EmptyCheck {
        slot: usize,
        exit: usize,
    },
    Assert(Assert),
    Backref(usize, bool),
    /// Runs the block after it up to `SubMatch`, then continues at `end`.
    Ahead {
        negated: bool,
        end: usize,
    },
    Behind {
        negated: bool,
        min: u32,
        max: u32,
        end: usize,
    },
    Atomic {
        end: usize,
    },
    Call(usize),
    IfGroup {
        group: usize,
        no: usize,
    },
    Keep,
    Fail,
    SubMatch,
    Match,
}

impl Inst {
    /// Sublime Text has another engine for patterns with these. Only there
    /// `\Z` also matches before a line feed at the end.
    fn is_special(&self) -> bool {
        let possessive = matches!(self, Inst::RepeatSet { greed: Greed::Possessive, .. });
        possessive
            || matches!(self, Inst::Backref(..) | Inst::Behind { .. } | Inst::Atomic { .. } | Inst::Call(_))
    }
}

/// Alternatives in their order, and which of them to try before each byte and
/// at the end of the text.
#[derive(Clone, Debug)]
pub struct Choice {
    targets: Vec<usize>,
    table: [u8; 257],
    lists: Vec<Box<[u32]>>,
}

impl Choice {
    #[inline]
    pub fn at(&self, next: Option<&u8>) -> &[u32] {
        &self.lists[self.table[next.map_or(256, |b| *b as usize)] as usize]
    }
}

/// Which second bytes can follow which first ones, both without their upper
/// three bits. Rules out most attempts to match a list of keywords.
#[derive(Clone, Copy, Default)]
pub struct Pairs([u32; 32]);

impl Pairs {
    #[inline]
    pub fn after(&self, first: u8) -> u32 {
        self.0[first as usize & 31]
    }

    fn add(&mut self, a: ByteSet, b: ByteSet) {
        let (a, b) = (a.fold(), b.fold());
        (0..32).filter(|i| a & (1 << i) != 0).for_each(|i| self.0[i] |= b);
    }
}

/// What is known about the first two bytes of a match.
#[derive(Default)]
struct Start {
    first: ByteSet,
    pairs: Pairs,
    /// Whether empty matches count.
    empty: bool,
    /// Steps that may still be taken to find out more.
    budget: u32,
}

impl Start {
    fn add(&mut self, first: ByteSet, second: ByteSet) {
        self.first.union(&first);
        self.pairs.add(first, second);
    }

    /// Characters, and what may come after them.
    fn add_chars(&mut self, chars: ByteSet, next: ByteSet) {
        self.add(chars.half(true), next);
        // Bytes above 127 are followed by the rest of their character.
        self.add(chars.half(false), ByteSet::ALL);
    }
}

struct Compiler {
    prog: Vec<Inst>,
    classes: Vec<Class>,
    needs: Vec<[Req; 2]>,
    choices: Vec<Choice>,
    slots: usize,
    groups: usize,
    names: Vec<(String, usize)>,
    /// Groups used as subroutines, with their compiled entry point.
    calls: Vec<(usize, usize)>,
    backrefs: bool,
}

fn err(message: &str) -> Error {
    Error { message: message.to_owned(), offset: 0 }
}

pub fn compile(p: Parsed, options: Options) -> Result<Regex, Error> {
    let mut c = Compiler {
        prog: vec![],
        classes: vec![],
        needs: vec![],
        choices: vec![],
        slots: p.groups * 2,
        groups: p.groups,
        names: p.names,
        calls: vec![],
        backrefs: false,
    };
    c.node(&p.ast)?;
    c.prog.push(Inst::Match);
    // Subroutines may call further groups, so the list can grow here.
    let mut done = 0;
    while done < c.calls.len() {
        let group = c.calls[done].0;
        c.calls[done].1 = c.prog.len();
        let body = if group == 0 { Some(&p.ast) } else { find_group(&p.ast, group) };
        c.node(body.ok_or_else(|| err("call to unknown group"))?)?;
        c.prog.push(Inst::SubMatch);
        done += 1;
    }
    for inst in &mut c.prog {
        if let Inst::Call(target) = inst {
            *target = c.calls.iter().find(|(g, _)| g == target).unwrap().1;
        }
    }
    if !options.search && !c.prog.iter().any(Inst::is_special) {
        for inst in &mut c.prog {
            if let Inst::Assert(a @ Assert::TextEndNl) = inst {
                *a = Assert::TextEnd;
            }
        }
    }
    let reqs = c.requirements();
    c.possessify(&reqs);
    c.fill_choices(&reqs);
    // `\K` moves the start, and a match before it counts as empty.
    let moves = c.prog.iter().any(|i| matches!(i, Inst::Keep));
    let mut start = Start { empty: !options.not_empty || moves, budget: 400, ..Start::default() };
    c.starts(0, &reqs, &mut start);
    let line_start = c.only_at_line_start(0, &mut 100);
    let (mut first, at_end) = reqs[0];
    first.intersect(&start.first);
    Ok(Regex {
        prog: c.prog,
        classes: c.classes,
        needs: c.needs,
        choices: c.choices,
        groups: p.groups,
        slots: c.slots,
        names: c.names,
        first,
        at_end: at_end && start.empty,
        not_empty: options.not_empty,
        pairs: start.pairs,
        line_start,
        has_backrefs: c.backrefs,
    })
}

fn find_group(ast: &Ast, index: usize) -> Option<&Ast> {
    match ast {
        Ast::Group(i, node) if *i == index => Some(node),
        Ast::Group(_, n) | Ast::Atomic(n) | Ast::Look { node: n, .. } | Ast::Repeat { node: n, .. } => {
            find_group(n, index)
        }
        Ast::Concat(v) | Ast::Alt(v) => v.iter().find_map(|n| find_group(n, index)),
        Ast::IfGroup(_, a, b) => find_group(a, index).or_else(|| find_group(b, index)),
        _ => None,
    }
}

/// Minimum and maximum length in characters.
fn width(ast: &Ast) -> (u32, Option<u32>) {
    match ast {
        Ast::Char(..) | Ast::Set(_) => (1, Some(1)),
        Ast::Concat(v) => v.iter().map(width).fold((0, Some(0)), |(a, b), (c, d)| {
            (a.saturating_add(c), b.zip(d).map(|(b, d)| b.saturating_add(d)))
        }),
        Ast::Alt(v) => v
            .iter()
            .map(width)
            .reduce(|(a, b), (c, d)| (a.min(c), b.zip(d).map(|(b, d)| b.max(d))))
            .unwrap_or((0, Some(0))),
        Ast::Repeat { node, min, max, .. } => {
            let (a, b) = width(node);
            (a.saturating_mul(*min), b.zip(*max).map(|(b, m)| b.saturating_mul(m)))
        }
        Ast::Group(_, n) | Ast::Atomic(n) => width(n),
        Ast::IfGroup(_, a, b) => {
            let ((a, b), (c, d)) = (width(a), width(b));
            (a.min(c), b.zip(d).map(|(b, d)| b.max(d)))
        }
        Ast::Backref(..) | Ast::Call(_) => (0, None),
        Ast::Empty | Ast::Look { .. } | Ast::Assert(_) | Ast::Keep | Ast::Fail => (0, Some(0)),
    }
}

/// Constraint on the byte after a position: allowed bytes, and whether the
/// end of the text is allowed.
pub type Req = (ByteSet, bool);

fn either(mut a: Req, b: Req) -> Req {
    a.0.union(&b.0);
    (a.0, a.1 | b.1)
}

fn both(mut a: Req, b: Req) -> Req {
    a.0.intersect(&b.0);
    (a.0, a.1 & b.1)
}

fn first_byte(c: char) -> u8 {
    c.encode_utf8(&mut [0; 4]).as_bytes()[0]
}

impl Compiler {
    /// For each instruction, what has to follow for it and everything after it
    /// to match.
    fn requirements(&self) -> Vec<Req> {
        let loops = self.prog.iter().enumerate().any(|(i, inst)| matches!(inst, Inst::Jump(to) if *to <= i));
        let mut reqs: Vec<Req> = vec![(ByteSet::default(), false); self.prog.len()];
        loop {
            let mut changed = false;
            for i in (0..self.prog.len()).rev() {
                let new = self.requirement(i, &reqs);
                changed |= new != reqs[i];
                reqs[i] = new;
            }
            // Without loops and subroutines everything is known at once.
            if !changed || !loops && self.calls.is_empty() {
                return reqs;
            }
        }
    }

    fn requirement(&self, i: usize, reqs: &[Req]) -> Req {
        let next = || reqs[i + 1];
        let newline = || {
            let mut s = ByteSet::default();
            s.insert(b'\n');
            (s, true)
        };
        match &self.prog[i] {
            Inst::Bytes(b) => {
                let mut s = ByteSet::default();
                s.insert(b[0]);
                (s, false)
            }
            Inst::Fold(c) => {
                let mut s = ByteSet::default();
                s.insert(first_byte(*c));
                fold_variants(*c).for_each(|v| s.insert(first_byte(v)));
                if matches!(c, 'k' | 'K' | 's' | 'S') || !c.is_ascii() {
                    s.insert_non_ascii();
                }
                (s, false)
            }
            Inst::Set(c) => (self.classes[*c].first_bytes(), false),
            Inst::RepeatSet { max: 0, .. } => next(),
            Inst::RepeatSet { class, min: 0, .. } => {
                either((self.classes[*class].first_bytes(), false), next())
            }
            Inst::RepeatSet { class, .. } => (self.classes[*class].first_bytes(), false),
            Inst::Split(a, b, _) => either(reqs[*a], reqs[*b]),
            Inst::Choose(c) => {
                let targets = self.choices[*c].targets.iter();
                targets.map(|t| reqs[*t]).reduce(either).expect("there are alternatives")
            }
            Inst::Jump(to) => reqs[*to],
            Inst::EmptyCheck { exit, .. } => either(next(), reqs[*exit]),
            Inst::Assert(Assert::LineEnd | Assert::TextEndNl) => both(newline(), next()),
            Inst::Assert(Assert::TextEnd) => both((ByteSet::default(), true), next()),
            Inst::Save(_) | Inst::Keep | Inst::Assert(_) => next(),
            Inst::Ahead { negated: false, end } => both(next(), reqs[*end]),
            Inst::Ahead { negated: true, end } => match (&self.prog[i + 1], &self.prog[i + 2]) {
                (Inst::Set(c), Inst::SubMatch) => {
                    let mut allowed = ByteSet::default();
                    allowed.insert_non_ascii();
                    let class = &self.classes[*c];
                    (0..128u8).filter(|&b| !class.contains_ascii(b)).for_each(|b| allowed.insert(b));
                    both((allowed, true), reqs[*end])
                }
                (Inst::Bytes(b), Inst::SubMatch) if b.len() == 1 => {
                    let mut allowed = ByteSet::ALL;
                    allowed.remove(b[0]);
                    both((allowed, true), reqs[*end])
                }
                _ => reqs[*end],
            },
            Inst::Behind { end, .. } => reqs[*end],
            Inst::Atomic { .. } => next(),
            Inst::Call(to) => reqs[*to],
            Inst::IfGroup { no, .. } => either(next(), reqs[*no]),
            Inst::Fail => (ByteSet::default(), false),
            Inst::Backref(..) | Inst::SubMatch | Inst::Match => (ByteSet::ALL, true),
        }
    }

    /// Collects how a match from `i` on can begin.
    fn starts(&self, i: usize, reqs: &[Req], out: &mut Start) {
        if out.budget == 0 {
            return out.add(ByteSet::ALL, ByteSet::ALL);
        }
        out.budget -= 1;
        let next = reqs.get(i + 1).map_or(ByteSet::ALL, |r| r.0);
        match &self.prog[i] {
            Inst::Bytes(b) => {
                let mut sets = [ByteSet::default(); 2];
                sets[0].insert(b[0]);
                match b.get(1) {
                    Some(b) => sets[1].insert(*b),
                    None => sets[1] = next,
                }
                out.add(sets[0], sets[1]);
            }
            Inst::Fold(_) => out.add_chars(reqs[i].0, next),
            Inst::Set(c) => out.add_chars(self.classes[*c].first_bytes(), next),
            Inst::RepeatSet { class, min, max, .. } => {
                let chars = self.classes[*class].first_bytes();
                let mut after = if *max > 1 { chars } else { ByteSet::default() };
                if *min < 2 {
                    after.union(&next);
                }
                if *max > 0 {
                    out.add_chars(chars, after);
                }
                if *min == 0 {
                    self.starts(i + 1, reqs, out);
                }
            }
            Inst::Split(a, b, _) => {
                self.starts(*a, reqs, out);
                self.starts(*b, reqs, out);
            }
            Inst::Choose(c) => {
                self.choices[*c].targets.iter().for_each(|t| self.starts(*t, reqs, out));
            }
            Inst::Jump(to) => self.starts(*to, reqs, out),
            Inst::EmptyCheck { exit, .. } => {
                self.starts(i + 1, reqs, out);
                self.starts(*exit, reqs, out);
            }
            Inst::Save(_) | Inst::Keep | Inst::Assert(_) | Inst::Atomic { .. } => {
                self.starts(i + 1, reqs, out);
            }
            Inst::Ahead { negated: false, end } if reqs[*end] == (ByteSet::ALL, true) => {
                self.starts(i + 1, reqs, out);
            }
            Inst::Ahead { end, .. } | Inst::Behind { end, .. } => self.starts(*end, reqs, out),
            Inst::Call(to) => self.starts(*to, reqs, out),
            Inst::IfGroup { no, .. } => {
                self.starts(i + 1, reqs, out);
                self.starts(*no, reqs, out);
            }
            Inst::Fail => {}
            Inst::Match if !out.empty => {}
            Inst::Backref(..) | Inst::SubMatch | Inst::Match => out.add(ByteSet::ALL, ByteSet::ALL),
        }
    }

    /// Does every way from `i` on begin with `^` or `\A`?
    fn only_at_line_start(&self, i: usize, budget: &mut u32) -> bool {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        match &self.prog[i] {
            Inst::Assert(Assert::LineStart | Assert::TextStart) => true,
            Inst::Assert(_) | Inst::Save(_) | Inst::Keep | Inst::Atomic { .. } => {
                self.only_at_line_start(i + 1, budget)
            }
            Inst::Split(a, b, _) => {
                self.only_at_line_start(*a, budget) && self.only_at_line_start(*b, budget)
            }
            Inst::Choose(c) => self.choices[*c].targets.iter().all(|t| self.only_at_line_start(*t, budget)),
            Inst::Jump(to) => self.only_at_line_start(*to, budget),
            Inst::Ahead { negated: false, end } => {
                self.only_at_line_start(i + 1, budget) || self.only_at_line_start(*end, budget)
            }
            Inst::Ahead { end, .. } | Inst::Behind { end, .. } => self.only_at_line_start(*end, budget),
            _ => false,
        }
    }

    /// Notes for every choice which alternatives the next byte leaves.
    fn fill_choices(&mut self, reqs: &[Req]) {
        for inst in &self.prog {
            if let Inst::Split(a, b, i) = inst {
                self.needs[*i] = [reqs[*a], reqs[*b]];
            }
        }
        for c in &mut self.choices {
            for next in 0..=256usize {
                let fits = |t: &&usize| match u8::try_from(next) {
                    Ok(b) => reqs[**t].0.contains(b),
                    Err(_) => reqs[**t].1,
                };
                let list: Box<[u32]> = c.targets.iter().filter(fits).map(|t| *t as u32).collect();
                let i = c.lists.iter().position(|l| *l == list).unwrap_or_else(|| {
                    // The last number that fits stands for all of them.
                    let full = c.lists.len() == usize::from(u8::MAX);
                    c.lists.push(if full { c.targets.iter().map(|t| *t as u32).collect() } else { list });
                    c.lists.len() - 1
                });
                let i = i.min(u8::MAX.into());
                c.table[next] = i as u8;
            }
        }
    }

    fn split(&mut self, a: usize, b: usize) -> Inst {
        self.needs.push([(ByteSet::ALL, true); 2]);
        Inst::Split(a, b, self.needs.len() - 1)
    }

    fn class(&mut self, c: &Class) -> usize {
        self.classes.iter().position(|x| x == c).unwrap_or_else(|| {
            self.classes.push(c.clone());
            self.classes.len() - 1
        })
    }

    fn name(&self, name: &str) -> Result<usize, Error> {
        self.names.iter().rev().find(|(n, _)| n == name).map(|n| n.1).ok_or_else(|| err("unknown group name"))
    }

    fn node(&mut self, ast: &Ast) -> Result<(), Error> {
        if self.prog.len() > MAX_PROGRAM {
            return Err(err("pattern too large"));
        }
        match ast {
            Ast::Empty => {}
            Ast::Char(c, true) => self.prog.push(Inst::Fold(*c)),
            Ast::Char(c, false) => {
                self.prog.push(Inst::Bytes(c.encode_utf8(&mut [0; 4]).as_bytes().into()));
            }
            Ast::Set(c) => {
                let i = self.class(c);
                self.prog.push(Inst::Set(i));
            }
            Ast::Concat(v) => {
                let mut i = 0;
                while i < v.len() {
                    let mut text = String::new();
                    while let Some(Ast::Char(c, false)) = v.get(i) {
                        text.push(*c);
                        i += 1;
                    }
                    if !text.is_empty() {
                        self.prog.push(Inst::Bytes(text.into_bytes().into()));
                    } else {
                        self.node(&v[i])?;
                        i += 1;
                    }
                }
            }
            Ast::Alt(v) => {
                let (mut targets, mut exits) = (Vec::new(), Vec::new());
                let at = self.prog.len();
                self.prog.push(Inst::Fail);
                for (i, n) in v.iter().enumerate() {
                    targets.push(self.prog.len());
                    self.node(n)?;
                    if i + 1 < v.len() {
                        exits.push(self.prog.len());
                        self.prog.push(Inst::Jump(0));
                    }
                }
                self.prog[at] = match targets[..] {
                    [only] => Inst::Jump(only),
                    [a, b] => self.split(a, b),
                    _ => {
                        self.choices.push(Choice { targets, table: [0; 257], lists: vec![] });
                        Inst::Choose(self.choices.len() - 1)
                    }
                };
                let end = self.prog.len();
                exits.into_iter().for_each(|e| self.prog[e] = Inst::Jump(end));
            }
            Ast::Repeat { node, min, max, greedy, possessive } => {
                self.repeat(node, *min, *max, *greedy, *possessive)?
            }
            Ast::Group(i, n) => {
                self.prog.push(Inst::Save(i * 2));
                self.node(n)?;
                self.prog.push(Inst::Save(i * 2 + 1));
            }
            Ast::Backref(to, fold) => {
                let i = match to {
                    BackrefTo::Index(i) => *i,
                    BackrefTo::Name(n) => self.name(n)?,
                };
                self.backrefs = true;
                // Grammars refer to groups of another pattern; the syntax
                // engine substitutes those before compiling for real.
                self.prog.push(if i < self.groups { Inst::Backref(i, *fold) } else { Inst::Fail });
            }
            Ast::Look { node, behind, negated } => {
                let at = self.prog.len();
                self.prog.push(Inst::Fail);
                self.node(node)?;
                self.prog.push(Inst::SubMatch);
                let end = self.prog.len();
                self.prog[at] = if *behind {
                    let (min, max) = width(node);
                    let max = max.unwrap_or(MAX_LOOKBEHIND).min(MAX_LOOKBEHIND);
                    Inst::Behind { negated: *negated, min, max, end }
                } else {
                    Inst::Ahead { negated: *negated, end }
                };
            }
            Ast::Atomic(n) => {
                let at = self.prog.len();
                self.prog.push(Inst::Fail);
                self.node(n)?;
                self.prog.push(Inst::SubMatch);
                self.prog[at] = Inst::Atomic { end: self.prog.len() };
            }
            Ast::Call(to) => {
                let i = match to {
                    CallTo::Index(i) => *i,
                    CallTo::Name(n) => self.name(n)?,
                };
                if i >= self.groups {
                    return Err(err("call to unknown group"));
                }
                if !self.calls.iter().any(|(g, _)| *g == i) {
                    self.calls.push((i, 0));
                }
                self.prog.push(Inst::Call(i));
            }
            Ast::IfGroup(group, yes, no) => {
                let at = self.prog.len();
                self.prog.push(Inst::Fail);
                self.node(yes)?;
                let jump = self.prog.len();
                self.prog.push(Inst::Fail);
                self.prog[at] = Inst::IfGroup { group: *group, no: self.prog.len() };
                self.node(no)?;
                self.prog[jump] = Inst::Jump(self.prog.len());
            }
            Ast::Assert(a) => self.prog.push(Inst::Assert(*a)),
            Ast::Keep => self.prog.push(Inst::Keep),
            Ast::Fail => self.prog.push(Inst::Fail),
        }
        Ok(())
    }

    fn repeat(
        &mut self,
        node: &Ast,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        possessive: bool,
    ) -> Result<(), Error> {
        let greed = match (possessive, greedy) {
            (true, _) => Greed::Possessive,
            (_, true) => Greed::Greedy,
            _ => Greed::Lazy,
        };
        let single = match node {
            Ast::Set(c) => Some(self.class(c)),
            Ast::Char(c, false) => {
                let class = Class::new(vec![Item::Range(*c, *c)], vec![], false, false);
                Some(self.class(&class))
            }
            _ => None,
        };
        if let Some(class) = single {
            self.prog.push(Inst::RepeatSet { class, min, max: max.unwrap_or(u32::MAX), greed });
            return Ok(());
        }
        if possessive {
            let inner =
                Ast::Repeat { node: Box::new(node.clone()), min, max, greedy: true, possessive: false };
            return self.node(&Ast::Atomic(Box::new(inner)));
        }
        for _ in 0..min {
            self.node(node)?;
        }
        match max {
            Some(max) => {
                let mut splits = Vec::new();
                for _ in min..max {
                    splits.push(self.prog.len());
                    self.prog.push(Inst::Fail);
                    self.node(node)?;
                }
                let end = self.prog.len();
                for s in splits {
                    self.prog[s] = if greedy { self.split(s + 1, end) } else { self.split(end, s + 1) };
                }
            }
            None => {
                let top = self.prog.len();
                self.prog.push(Inst::Fail);
                let slot = (width(node).0 == 0).then(|| {
                    self.slots += 1;
                    self.prog.push(Inst::Save(self.slots - 1));
                    self.slots - 1
                });
                self.node(node)?;
                if let Some(slot) = slot {
                    let exit = self.prog.len() + 2;
                    self.prog.push(Inst::EmptyCheck { slot, exit });
                }
                self.prog.push(Inst::Jump(top));
                let end = self.prog.len();
                self.prog[top] = if greedy { self.split(top + 1, end) } else { self.split(end, top + 1) };
            }
        }
        Ok(())
    }

    /// Turns greedy loops possessive when what follows can never match a
    /// character of the loop, so there is no point in giving any back.
    fn possessify(&mut self, reqs: &[Req]) {
        for i in 0..self.prog.len() - 1 {
            let Inst::RepeatSet { class, greed: Greed::Greedy, min, max } = self.prog[i] else { continue };
            let mut overlap = self.classes[class].first_bytes();
            overlap.intersect(&reqs[i + 1].0);
            if overlap.is_empty() || matches!(self.prog[i + 1], Inst::Match) {
                self.prog[i] = Inst::RepeatSet { class, min, max, greed: Greed::Possessive };
            }
        }
    }
}
