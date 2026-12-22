//! Pattern text to syntax tree.

use crate::class::{Class, Item, Prop, fold_variants};
use crate::{Error, Options};

#[derive(Clone, Debug)]
pub enum Ast {
    Empty,
    Char(char, bool),
    Set(Class),
    Concat(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat {
        node: Box<Ast>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        possessive: bool,
    },
    Group(usize, Box<Ast>),
    Backref(BackrefTo, bool),
    Look {
        node: Box<Ast>,
        behind: bool,
        negated: bool,
    },
    Atomic(Box<Ast>),
    Call(CallTo),
    /// `(?(group)yes|no)`
    IfGroup(usize, Box<Ast>, Box<Ast>),
    Assert(Assert),
    Keep,
    /// Never matches: `(*FAIL)`, and the empty class.
    Fail,
}

#[derive(Clone, Debug)]
pub enum BackrefTo {
    Index(usize),
    Name(String),
}

#[derive(Clone, Debug)]
pub enum CallTo {
    Index(usize),
    Name(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assert {
    LineStart,
    LineEnd,
    TextStart,
    TextEnd,
    TextEndNl,
    Word,
    NotWord,
    Anchor,
}

pub struct Parsed {
    pub ast: Ast,
    pub groups: usize,
    pub names: Vec<(String, usize)>,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    groups: usize,
    names: Vec<(String, usize)>,
    depth: usize,
    search: bool,
    /// With named groups, Oniguruma stops capturing plain ones.
    named_only: bool,
}

type Flags = Options;

pub fn parse(src: &str, options: Options) -> Result<Parsed, Error> {
    let mut p =
        Parser { src, pos: 0, groups: 1, names: vec![], depth: 0, search: options.search, named_only: false };
    let mut flags = options;
    let ast = p.alternation(&mut flags)?;
    if p.pos < src.len() {
        return Err(p.err("unmatched )"));
    }
    Ok(Parsed { ast, groups: p.groups, names: p.names })
}

impl Parser<'_> {
    fn err(&self, message: &str) -> Error {
        Error { message: message.to_owned(), offset: self.pos }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, s: &str) -> bool {
        let hit = self.src[self.pos..].starts_with(s);
        if hit {
            self.pos += s.len();
        }
        hit
    }

    fn until(&mut self, end: char) -> Result<String, Error> {
        let rest = &self.src[self.pos..];
        let i = rest.find(end).ok_or_else(|| self.err(&format!("missing {end}")))?;
        self.pos += i + end.len_utf8();
        Ok(rest[..i].to_owned())
    }

    /// Parses up to `)` or the end. Inline flags such as `(?i)` stay active
    /// until the end of the enclosing group, across alternatives.
    fn alternation(&mut self, flags: &mut Flags) -> Result<Ast, Error> {
        self.depth += 1;
        if self.depth > 200 {
            return Err(self.err("pattern nested too deeply"));
        }
        let mut alts = vec![self.concat(flags)?];
        while self.eat("|") {
            alts.push(self.concat(flags)?);
        }
        self.depth -= 1;
        Ok(if alts.len() == 1 { alts.pop().unwrap() } else { Ast::Alt(alts) })
    }

    fn skip_extended(&mut self, flags: &Flags) {
        if !flags.extended {
            return;
        }
        while let Some(c) = self.peek() {
            if c == '#' {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.bump();
                }
            } else if c.is_whitespace() {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn concat(&mut self, flags: &mut Flags) -> Result<Ast, Error> {
        let mut items = Vec::new();
        loop {
            self.skip_extended(flags);
            match self.peek() {
                None | Some('|') | Some(')') => break,
                _ => {}
            }
            let Some(atom) = self.atom(flags)? else { continue };
            items.push(self.quantified(atom, flags)?);
        }
        Ok(match items.len() {
            0 => Ast::Empty,
            1 => items.pop().unwrap(),
            _ => Ast::Concat(items),
        })
    }

    fn quantified(&mut self, mut atom: Ast, flags: &Flags) -> Result<Ast, Error> {
        loop {
            self.skip_extended(flags);
            let (min, max, interval) = match self.peek() {
                Some('*') => (0, None, false),
                Some('+') => (1, None, false),
                Some('?') => (0, Some(1), false),
                Some('{') => match self.interval() {
                    Some((min, max)) => (min, max, true),
                    None => return Ok(atom),
                },
                _ => return Ok(atom),
            };
            if !interval {
                self.bump();
            }
            let greedy = !self.eat("?");
            // `{n,m}+` is a nested quantifier in Oniguruma's Ruby syntax.
            let possessive = greedy && !interval && self.eat("+");
            if max.is_some_and(|m| m < min) {
                return Err(self.err("invalid repeat range"));
            }
            atom = Ast::Repeat { node: Box::new(atom), min, max, greedy, possessive };
        }
    }

    /// Reads `{n}`, `{n,}`, `{,m}` or `{n,m}`; anything else is literal text.
    fn interval(&mut self) -> Option<(u32, Option<u32>)> {
        let rest = &self.src[self.pos + 1..];
        let end = rest.find('}')?;
        let body = &rest[..end];
        let (a, b) = match body.split_once(',') {
            Some((a, b)) => (a, Some(b)),
            None => (body, None),
        };
        let num = |s: &str| s.parse::<u32>().ok().filter(|&n| n <= 100_000);
        let min = if a.is_empty() && b.is_some_and(|b| !b.is_empty()) { 0 } else { num(a)? };
        let max = match b {
            None => Some(min),
            Some("") => None,
            Some(b) => Some(num(b)?),
        };
        self.pos += end + 2;
        Some((min, max))
    }

    fn atom(&mut self, flags: &mut Flags) -> Result<Option<Ast>, Error> {
        let c = self.bump().unwrap();
        Ok(Some(match c {
            '.' => {
                if flags.dot_all {
                    Ast::Set(Class::prop(Prop::Any, false))
                } else {
                    Ast::Set(Class::new(vec![Item::Range('\n', '\n')], vec![], true, false))
                }
            }
            '^' => Ast::Assert(Assert::LineStart),
            '$' => Ast::Assert(Assert::LineEnd),
            '[' => Ast::Set(self.class(flags)?),
            '(' => return self.group(flags),
            '\\' => self.escape(flags)?,
            c => self.literal(c, flags),
        }))
    }

    fn literal(&self, c: char, flags: &Flags) -> Ast {
        Ast::Char(c, flags.ignore_case && fold_variants(c).next().is_some())
    }

    fn close(&mut self) -> Result<(), Error> {
        if self.eat(")") { Ok(()) } else { Err(self.err("missing )")) }
    }

    fn group(&mut self, flags: &mut Flags) -> Result<Option<Ast>, Error> {
        if self.eat("*") {
            let verb = self.until(')')?;
            return match verb.as_str() {
                "FAIL" | "F" => Ok(Some(Ast::Fail)),
                _ => Err(self.err("unsupported verb")),
            };
        }
        if !self.eat("?") {
            let index = if self.named_only {
                0
            } else {
                self.groups += 1;
                self.groups - 1
            };
            let inner = self.alternation(&mut flags.clone())?;
            self.close()?;
            return Ok(Some(if index == 0 { inner } else { Ast::Group(index, Box::new(inner)) }));
        }
        if self.eat("#") {
            self.until(')')?;
            return Ok(None);
        }
        let look = [("=", false, false), ("!", false, true), ("<=", true, false), ("<!", true, true)];
        for (tok, behind, negated) in look {
            if self.eat(tok) {
                let node = Box::new(self.alternation(&mut flags.clone())?);
                self.close()?;
                return Ok(Some(Ast::Look { node, behind, negated }));
            }
        }
        if self.eat(">") {
            let node = self.alternation(&mut flags.clone())?;
            self.close()?;
            return Ok(Some(Ast::Atomic(Box::new(node))));
        }
        let name_end = if self.eat("P<") || self.eat("<") {
            Some('>')
        } else if self.eat("'") {
            Some('\'')
        } else {
            None
        };
        if let Some(end) = name_end {
            let name = self.until(end)?;
            let index = self.groups;
            self.groups += 1;
            self.names.push((name, index));
            let node = self.alternation(&mut flags.clone())?;
            self.close()?;
            return Ok(Some(Ast::Group(index, Box::new(node))));
        }
        if self.eat("P=") {
            let name = self.until(')')?;
            return Ok(Some(Ast::Backref(BackrefTo::Name(name), flags.ignore_case)));
        }
        if self.eat("P>") || self.eat("&") {
            return Ok(Some(Ast::Call(CallTo::Name(self.until(')')?))));
        }
        if self.eat("(") {
            let cond = self.until(')')?;
            let cond = cond.trim_matches(|c| matches!(c, '<' | '>' | '\''));
            // Groups for calls from elsewhere, which match nothing here.
            if cond == "DEFINE" {
                let groups = self.concat(&mut flags.clone())?;
                self.close()?;
                return Ok(Some(Ast::Atomic(Box::new(Ast::Alt(vec![Ast::Empty, groups])))));
            }
            let index = match cond.parse() {
                Ok(n) => n,
                Err(_) => self
                    .names
                    .iter()
                    .find(|(n, _)| n == cond)
                    .map(|n| n.1)
                    .ok_or_else(|| self.err("unknown group in condition"))?,
            };
            let mut inner = *flags;
            let yes = self.concat(&mut inner)?;
            let no = if self.eat("|") { self.concat(&mut inner)? } else { Ast::Empty };
            self.close()?;
            return Ok(Some(Ast::IfGroup(index, Box::new(yes), Box::new(no))));
        }
        self.flag_group(flags)
    }

    fn flag_group(&mut self, flags: &mut Flags) -> Result<Option<Ast>, Error> {
        let mut new = *flags;
        let mut on = true;
        let digits = self.src[self.pos..].bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let n = self.src[self.pos..self.pos + digits].parse().map_err(|_| self.err("bad group"))?;
            self.pos += digits;
            self.close()?;
            return Ok(Some(Ast::Call(CallTo::Index(n))));
        }
        loop {
            match self.bump() {
                Some('i') => new.ignore_case = on,
                Some('x') => new.extended = on,
                // Ruby's `m` and Perl's `s` both let the dot match newlines.
                Some('m' | 's') => new.dot_all = on,
                Some('u' | 'a' | 'd' | 'L' | 'U' | 'n') => {}
                Some('R') => {
                    self.close()?;
                    return Ok(Some(Ast::Call(CallTo::Index(0))));
                }
                Some('-') => on = false,
                Some(')') => {
                    *flags = new;
                    return Ok(None);
                }
                Some(':') => {
                    let node = self.alternation(&mut new)?;
                    self.close()?;
                    // Keep the node grouped so quantifiers apply to all of it.
                    return Ok(Some(match node {
                        Ast::Concat(_) | Ast::Alt(_) | Ast::Empty => Ast::Concat(vec![node]),
                        n => n,
                    }));
                }
                _ => return Err(self.err("unsupported group")),
            }
        }
    }

    fn hex(&mut self, max: usize) -> Result<char, Error> {
        let rest = &self.src[self.pos..];
        let n = rest.bytes().take(max).take_while(u8::is_ascii_hexdigit).count();
        let value = u32::from_str_radix(&rest[..n], 16).unwrap_or(0);
        self.pos += n;
        char::from_u32(value).ok_or_else(|| self.err("invalid code point"))
    }

    /// Escapes that mean a single character both inside and outside classes.
    fn char_escape(&mut self, c: char) -> Result<char, Error> {
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'f' => '\x0C',
            'v' => '\x0B',
            'a' => '\x07',
            'e' => '\x1B',
            'x' => {
                if self.eat("{") {
                    let c = self.hex(8)?;
                    if !self.eat("}") {
                        return Err(self.err("missing }"));
                    }
                    c
                } else {
                    self.hex(2)?
                }
            }
            'u' => self.hex(4)?,
            '0'..='7' => {
                let mut v = c as u32 - 48;
                for _ in 0..2 {
                    match self.peek() {
                        Some(d @ '0'..='7') => {
                            v = v * 8 + d as u32 - 48;
                            self.pos += 1;
                        }
                        _ => break,
                    }
                }
                char::from_u32(v).unwrap_or('\0')
            }
            c => c,
        })
    }

    fn class_escape(&mut self, c: char) -> Result<Option<Item>, Error> {
        Ok(Some(match c {
            'w' => Item::Prop(Prop::Word, false),
            'W' => Item::Prop(Prop::Word, true),
            'd' => Item::Prop(Prop::Digit, false),
            'D' => Item::Prop(Prop::Digit, true),
            's' => Item::Prop(Prop::Space, false),
            'S' => Item::Prop(Prop::Space, true),
            'h' | 'H' if self.search => {
                let blank =
                    Class::new(vec![Item::Range(' ', ' '), Item::Range('\t', '\t')], vec![], c == 'H', false);
                Item::Nested(blank)
            }
            'h' => Item::Prop(Prop::XDigit, false),
            'H' => Item::Prop(Prop::XDigit, true),
            'p' | 'P' if self.search && self.peek().is_some_and(|c| "LMNPSZC".contains(c)) => {
                let name = self.bump().unwrap_or_default().to_string();
                let prop = Prop::from_name(&name).ok_or_else(|| self.err("unknown character property"))?;
                Item::Prop(prop, c == 'P')
            }
            // Without a brace it is only a letter.
            'p' | 'P' if self.eat("{") => {
                let name = self.until('}')?;
                let (name, inverted) = match name.strip_prefix('^') {
                    Some(n) => (n, true),
                    None => (name.as_str(), false),
                };
                let prop = Prop::from_name(name).ok_or_else(|| self.err("unknown character property"))?;
                Item::Prop(prop, (c == 'P') != inverted)
            }
            _ => return Ok(None),
        }))
    }

    fn escape(&mut self, flags: &Flags) -> Result<Ast, Error> {
        let c = self.bump().ok_or_else(|| self.err("trailing backslash"))?;
        if let Some(item) = self.class_escape(c)? {
            return Ok(Ast::Set(Class::new(vec![item], vec![], false, false)));
        }
        Ok(match c {
            '<' | '>' if self.search => {
                let word = Class::new(vec![Item::Prop(Prop::Word, false)], vec![], false, false);
                let node = Box::new(Ast::Set(word));
                Ast::Concat(vec![
                    Ast::Assert(Assert::Word),
                    Ast::Look { node, behind: c == '>', negated: false },
                ])
            }
            '`' if self.search => Ast::Assert(Assert::TextStart),
            '\'' if self.search => Ast::Assert(Assert::TextEnd),
            'A' => Ast::Assert(Assert::TextStart),
            'z' => Ast::Assert(Assert::TextEnd),
            'Z' => Ast::Assert(Assert::TextEndNl),
            'b' => Ast::Assert(Assert::Word),
            'B' => Ast::Assert(Assert::NotWord),
            'G' => Ast::Assert(Assert::Anchor),
            'K' => Ast::Keep,
            'R' => Ast::Atomic(Box::new(Ast::Alt(vec![
                Ast::Concat(vec![Ast::Char('\r', false), Ast::Char('\n', false)]),
                Ast::Set(Class::new(
                    vec![
                        Item::Range('\n', '\r'),
                        Item::Range('\u{85}', '\u{85}'),
                        Item::Range('\u{2028}', '\u{2029}'),
                    ],
                    vec![],
                    false,
                    false,
                )),
            ]))),
            'X' => Ast::Set(Class::prop(Prop::Any, false)),
            'N' => Ast::Set(Class::new(vec![Item::Range('\n', '\n')], vec![], true, false)),
            'k' | 'g' => {
                let end = match self.bump() {
                    Some('<') => '>',
                    Some('\'') => '\'',
                    Some('{') => '}',
                    _ => return Err(self.err("invalid reference")),
                };
                let name = self.until(end)?;
                let index = match name.parse::<i64>() {
                    Ok(n) if n < 0 => Some((self.groups as i64 + n).max(0) as usize),
                    Ok(n) => Some(n as usize),
                    Err(_) => None,
                };
                match (c, index) {
                    ('k', Some(i)) => Ast::Backref(BackrefTo::Index(i), flags.ignore_case),
                    ('k', None) => Ast::Backref(BackrefTo::Name(name), flags.ignore_case),
                    (_, Some(i)) => Ast::Call(CallTo::Index(i)),
                    (_, None) => Ast::Call(CallTo::Name(name)),
                }
            }
            '1'..='9' => {
                let rest = &self.src[self.pos - 1..];
                let n = rest.bytes().take(2).take_while(u8::is_ascii_digit).count();
                let two: usize = rest[..n].parse().unwrap();
                let (value, len) = if n == 2 && two >= self.groups { (c as usize - 48, 1) } else { (two, n) };
                self.pos += len - 1;
                Ast::Backref(BackrefTo::Index(value), flags.ignore_case)
            }
            c => {
                let c = self.char_escape(c)?;
                self.literal(c, flags)
            }
        })
    }

    /// Whether a name such as `:alpha:]` follows, and not only a colon.
    fn is_posix(&self) -> bool {
        let rest = self.src[self.pos..].strip_prefix(':').unwrap_or_default();
        let name =
            rest.strip_prefix('^').unwrap_or(rest).trim_start_matches(|c: char| c.is_ascii_alphanumeric());
        name.starts_with(":]")
    }

    /// Parses the inside of `[...]`; the opening bracket was consumed.
    fn class(&mut self, flags: &Flags) -> Result<Class, Error> {
        self.depth += 1;
        if self.depth > 200 {
            return Err(self.err("class nested too deeply"));
        }
        let negated = self.eat("^");
        let mut items: Vec<Item> = Vec::new();
        let mut parts: Vec<Class> = Vec::new();
        let mut first = true;
        loop {
            let c = self.bump().ok_or_else(|| self.err("missing ]"))?;
            let item = match c {
                ']' if !first => break,
                '[' if self.is_posix() && self.eat(":") => {
                    let name = self.until(':')?;
                    if !self.eat("]") {
                        return Err(self.err("invalid POSIX class"));
                    }
                    let (name, neg) = match name.strip_prefix('^') {
                        Some(n) => (n, true),
                        None => (name.as_str(), false),
                    };
                    Item::Prop(Prop::from_name(name).ok_or_else(|| self.err("unknown POSIX class"))?, neg)
                }
                '[' if !self.search => Item::Nested(self.class(flags)?),
                '&' if !self.search && self.eat("&") => {
                    parts.push(Class::new(std::mem::take(&mut items), vec![], false, flags.ignore_case));
                    first = false;
                    continue;
                }
                '\\' => {
                    let e = self.bump().ok_or_else(|| self.err("trailing backslash"))?;
                    match self.class_escape(e)? {
                        Some(i) => i,
                        None => {
                            let c = if e == 'b' { '\x08' } else { self.char_escape(e)? };
                            self.range(c)?
                        }
                    }
                }
                c => self.range(c)?,
            };
            items.push(item);
            first = false;
        }
        self.depth -= 1;
        if !parts.is_empty() {
            // `[a&&b&&c]`: the last part holds the items, the rest restrict it.
            let last = Class::new(items, vec![], false, flags.ignore_case);
            let first = parts.remove(0);
            parts.push(last);
            return Ok(Class::new(vec![Item::Nested(first)], parts, negated, false));
        }
        Ok(Class::new(items, vec![], negated, flags.ignore_case))
    }

    /// Completes `lo-hi` if a range follows, else yields a single character.
    fn range(&mut self, lo: char) -> Result<Item, Error> {
        let rest = &self.src[self.pos..];
        let mut it = rest.chars();
        if it.next() != Some('-') || matches!(it.next(), Some(']') | None) {
            return Ok(Item::Range(lo, lo));
        }
        let save = self.pos;
        self.pos += 1;
        let hi = match self.bump().unwrap() {
            '\\' => {
                let e = self.bump().ok_or_else(|| self.err("trailing backslash"))?;
                if "wWdDsShHpP".contains(e) {
                    self.pos = save;
                    return Ok(Item::Range(lo, lo));
                }
                self.char_escape(e)?
            }
            '[' if !self.search || self.is_posix() => {
                self.pos = save;
                return Ok(Item::Range(lo, lo));
            }
            c => c,
        };
        if hi < lo {
            return Err(self.err("empty range in class"));
        }
        Ok(Item::Range(lo, hi))
    }
}
