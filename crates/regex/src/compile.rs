//! Syntax tree to matcher program.

use crate::class::{ByteSet, Class, Item, fold_variants};
use crate::parse::{Assert, Ast, BackrefTo, CallTo, Parsed};
use crate::{Error, Regex};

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
    /// Continue at `.0`, on failure at `.1`.
    Split(usize, usize),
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

struct Compiler {
    prog: Vec<Inst>,
    classes: Vec<Class>,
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

pub fn compile(p: Parsed) -> Result<Regex, Error> {
    let mut c = Compiler {
        prog: vec![],
        classes: vec![],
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
    c.possessify();
    let (first, at_end) = c.first(&p.ast, (ByteSet::ALL, true));
    Ok(Regex {
        prog: c.prog,
        classes: c.classes,
        groups: p.groups,
        slots: c.slots,
        names: c.names,
        first,
        at_end,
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
type Req = (ByteSet, bool);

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
    fn first(&self, ast: &Ast, next: Req) -> Req {
        let newline = || {
            let mut s = ByteSet::default();
            s.insert(b'\n');
            s
        };
        match ast {
            Ast::Empty | Ast::Keep => next,
            Ast::Char(c, fold) => {
                let mut s = ByteSet::default();
                s.insert(first_byte(*c));
                if *fold {
                    fold_variants(*c).for_each(|v| s.insert(first_byte(v)));
                    if matches!(c, 'k' | 'K' | 's' | 'S') || !c.is_ascii() {
                        s.insert_non_ascii();
                    }
                }
                (s, false)
            }
            Ast::Set(c) => (c.first_bytes(), false),
            Ast::Concat(v) => v.iter().rev().fold(next, |next, n| self.first(n, next)),
            Ast::Alt(v) => v.iter().map(|n| self.first(n, next)).reduce(either).unwrap_or(next),
            Ast::Repeat { node, min, max, .. } => {
                if *max == Some(0) {
                    return next;
                }
                let inner = self.first(node, next);
                if *min == 0 { either(inner, next) } else { inner }
            }
            Ast::Group(_, n) | Ast::Atomic(n) => self.first(n, next),
            Ast::Look { node, behind: false, negated: false } => {
                both(self.first(node, (ByteSet::ALL, true)), next)
            }
            Ast::Look { node, behind: false, negated: true } => match &**node {
                Ast::Set(c) => {
                    let mut allowed = ByteSet::default();
                    allowed.insert_non_ascii();
                    (0..128u8).filter(|&b| !c.contains_ascii(b)).for_each(|b| allowed.insert(b));
                    both((allowed, true), next)
                }
                _ => next,
            },
            Ast::Look { .. } => next,
            Ast::Assert(Assert::LineEnd | Assert::TextEndNl) => both((newline(), true), next),
            Ast::Assert(Assert::TextEnd) => both((ByteSet::default(), true), next),
            Ast::Assert(_) => next,
            Ast::Backref(..) | Ast::Call(_) => (ByteSet::ALL, true),
            Ast::IfGroup(_, a, b) => either(self.first(a, next), self.first(b, next)),
            Ast::Fail => (ByteSet::default(), false),
        }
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
                let mut exits = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 == v.len() {
                        self.node(n)?;
                        break;
                    }
                    let split = self.prog.len();
                    self.prog.push(Inst::Split(split + 1, 0));
                    self.node(n)?;
                    exits.push(self.prog.len());
                    self.prog.push(Inst::Jump(0));
                    self.prog[split] = Inst::Split(split + 1, self.prog.len());
                }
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
        let split = |a: usize, b: usize| if greedy { Inst::Split(a, b) } else { Inst::Split(b, a) };
        match max {
            Some(max) => {
                let mut splits = Vec::new();
                for _ in min..max {
                    splits.push(self.prog.len());
                    self.prog.push(Inst::Fail);
                    self.node(node)?;
                }
                let end = self.prog.len();
                splits.into_iter().for_each(|s| self.prog[s] = split(s + 1, end));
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
                self.prog[top] = split(top + 1, self.prog.len());
            }
        }
        Ok(())
    }

    /// Turns greedy loops possessive when what follows can never match a
    /// character of the loop, so there is no point in giving any back.
    fn possessify(&mut self) {
        for i in 0..self.prog.len() - 1 {
            let Inst::RepeatSet { class, greed: Greed::Greedy, min, max } = self.prog[i] else { continue };
            let first = match &self.prog[i + 1] {
                Inst::Bytes(b) => {
                    let mut s = ByteSet::default();
                    s.insert(b[0]);
                    s
                }
                Inst::Set(c) => self.classes[*c].first_bytes(),
                Inst::RepeatSet { class, min: 1.., .. } => self.classes[*class].first_bytes(),
                Inst::Match => ByteSet::default(),
                _ => continue,
            };
            let mut overlap = self.classes[class].first_bytes();
            overlap.intersect(&first);
            if overlap.is_empty() {
                self.prog[i] = Inst::RepeatSet { class, min, max, greed: Greed::Possessive };
            }
        }
    }
}
