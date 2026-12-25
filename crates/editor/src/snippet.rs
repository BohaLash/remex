//! Snippets and the replacement strings they share with find and replace.

use remex_config::{Value, xml};
use remex_regex::{Captures, Options, Regex};
use std::ops::Range;

/// Text to insert with the places to visit in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expansion {
    pub text: String,
    /// In the order they are visited; the last one is where to end up.
    pub fields: Vec<Vec<Range<usize>>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Keep,
    Upper,
    Lower,
}

/// Expands a replacement such as `\U$1\E-${name}(?2:yes:no)`.
pub fn expand_replacement(format: &str, text: &str, caps: &Captures) -> String {
    let chars: Vec<char> = format.chars().collect();
    let group = |n: usize| caps.get(n).map_or("", |r| &text[r]);
    let (mut out, mut at) = (String::new(), 0);
    format_until(&chars, &mut at, &[], &group, &mut out);
    out
}

fn format_until<'a>(
    chars: &[char],
    at: &mut usize,
    stop: &[char],
    group: &dyn Fn(usize) -> &'a str,
    out: &mut String,
) {
    let (mut mode, mut once) = (Case::Keep, Case::Keep);
    let push = |text: &str, mode: Case, once: &mut Case, out: &mut String| {
        for c in text.chars() {
            match if *once == Case::Keep { mode } else { *once } {
                Case::Keep => out.push(c),
                Case::Upper => out.extend(c.to_uppercase()),
                Case::Lower => out.extend(c.to_lowercase()),
            }
            *once = Case::Keep;
        }
    };
    let digits = |at: &mut usize| {
        let from = *at;
        while chars.get(*at).is_some_and(char::is_ascii_digit) {
            *at += 1;
        }
        chars[from..*at].iter().collect::<String>().parse::<usize>().ok()
    };
    while let Some(&c) = chars.get(*at) {
        if stop.contains(&c) {
            return;
        }
        *at += 1;
        match c {
            '\\' => {
                let Some(&e) = chars.get(*at) else { return out.push('\\') };
                *at += 1;
                match e {
                    'U' => mode = Case::Upper,
                    'L' => mode = Case::Lower,
                    'E' => mode = Case::Keep,
                    'u' => once = Case::Upper,
                    'l' => once = Case::Lower,
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => {}
                    '0'..='9' => push(group(e as usize - '0' as usize), mode, &mut once, out),
                    _ => out.push(e),
                }
            }
            '$' if chars.get(*at).is_some_and(char::is_ascii_digit) => {
                // One digit, or two if there is a group for them.
                let n = chars[*at] as usize - '0' as usize;
                *at += 1;
                let two = chars.get(*at).and_then(|c| c.to_digit(10)).map(|d| n * 10 + d as usize);
                match two.filter(|n| !group(*n).is_empty()) {
                    Some(n) => {
                        *at += 1;
                        push(group(n), mode, &mut once, out);
                    }
                    None => push(group(n), mode, &mut once, out),
                }
            }
            '$' if chars.get(*at) == Some(&'&') => {
                *at += 1;
                push(group(0), mode, &mut once, out);
            }
            '$' if chars.get(*at) == Some(&'{') => {
                *at += 1;
                let n = digits(at);
                while chars.get(*at).is_some_and(|c| *c != '}') {
                    *at += 1;
                }
                *at += 1;
                push(n.map_or("", group), mode, &mut once, out);
            }
            '(' if chars.get(*at) == Some(&'?') && chars.get(*at + 1).is_some_and(char::is_ascii_digit) => {
                *at += 1;
                let present = digits(at).is_some_and(|n| !group(n).is_empty());
                if chars.get(*at) == Some(&':') {
                    *at += 1;
                }
                let (mut yes, mut no) = (String::new(), String::new());
                format_until(chars, at, &[':', ')'], group, &mut yes);
                if chars.get(*at) == Some(&':') {
                    *at += 1;
                    format_until(chars, at, &[')'], group, &mut no);
                }
                *at += 1;
                push(if present { &yes } else { &no }, mode, &mut once, out);
            }
            c => push(c.encode_utf8(&mut [0; 4]), mode, &mut once, out),
        }
    }
}

struct Expander<'a> {
    chars: Vec<char>,
    at: usize,
    vars: &'a dyn Fn(&str) -> Option<String>,
    out: String,
    fields: Vec<(usize, Range<usize>)>,
    /// `${1/…}`: where to insert which transformation of a field.
    mirrors: Vec<(usize, usize, String, String, String)>,
}

/// Expands a snippet. Line breaks are followed by `indent`, tabs are replaced
/// by `tab`.
pub fn expand(snippet: &str, indent: &str, tab: &str, vars: &dyn Fn(&str) -> Option<String>) -> Expansion {
    let mut text = String::with_capacity(snippet.len());
    for c in snippet.chars() {
        match c {
            '\r' => {}
            '\n' => {
                text.push('\n');
                text.push_str(indent);
            }
            '\t' => text.push_str(tab),
            c => text.push(c),
        }
    }
    let mut e = Expander {
        chars: text.chars().collect(),
        at: 0,
        vars,
        out: String::new(),
        fields: vec![],
        mirrors: vec![],
    };
    e.run(false);
    let Expander { mut out, mut fields, mirrors, .. } = e;
    // Fields without text of their own repeat the first one that has some.
    let filled: Vec<(usize, String)> =
        (fields.iter()).filter(|f| !f.1.is_empty()).map(|f| (f.0, out[f.1.clone()].to_owned())).collect();
    let value = |n: usize| filled.iter().find(|f| f.0 == n).map_or("", |f| &f.1);
    let mut inserts: Vec<(usize, String, Option<usize>)> = (fields.iter().enumerate())
        .filter(|(_, f)| f.1.is_empty() && !value(f.0).is_empty())
        .map(|(i, f)| (f.1.start, value(f.0).to_owned(), Some(i)))
        .collect();
    for (at, n, re, format, flags) in mirrors {
        inserts.push((at, transform(value(n), &re, &format, &flags), None));
    }
    inserts.sort_by_key(|i| std::cmp::Reverse(i.0));
    for (at, text, own) in inserts {
        out.insert_str(at, &text);
        for (i, f) in fields.iter_mut().enumerate() {
            if Some(i) == own {
                f.1.end += text.len();
            } else {
                if f.1.start > at || (f.1.start == at && own.is_some_and(|o| o < i)) {
                    f.1.start += text.len();
                }
                if f.1.end > at || f.1.end < f.1.start {
                    f.1.end += text.len();
                }
            }
        }
    }
    let mut numbers: Vec<usize> = fields.iter().map(|f| f.0).collect();
    numbers.sort_by_key(|n| if *n == 0 { usize::MAX } else { *n });
    numbers.dedup();
    if numbers.last() != Some(&0) {
        numbers.push(0);
        fields.push((0, out.len()..out.len()));
    }
    let of = |n: &usize| fields.iter().filter(|f| f.0 == *n).map(|f| f.1.clone()).collect();
    Expansion { fields: numbers.iter().map(of).collect(), text: out }
}

fn transform(text: &str, re: &str, format: &str, flags: &str) -> String {
    let options = Options { ignore_case: flags.contains('i'), search: true, ..Options::default() };
    match Regex::with_options(re, options) {
        Ok(re) => crate::metadata::replace(&re, text, format, flags.contains('g')),
        Err(_) => text.to_owned(),
    }
}

impl Expander<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn name(&mut self) -> String {
        let from = self.at;
        let digits = self.peek().is_some_and(|c| c.is_ascii_digit());
        while self
            .peek()
            .is_some_and(|c| if digits { c.is_ascii_digit() } else { c.is_alphanumeric() || c == '_' })
        {
            self.at += 1;
        }
        self.chars[from..self.at].iter().collect()
    }

    /// Text up to an unescaped slash, which is skipped.
    fn part(&mut self, end: char) -> String {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.at += 1;
            if c == end {
                break;
            }
            if c == '\\'
                && let Some(n) = self.peek()
            {
                self.at += 1;
                if n != end {
                    out.push('\\');
                }
                out.push(n);
                continue;
            }
            out.push(c);
        }
        out
    }

    fn run(&mut self, nested: bool) {
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                '}' if nested => return,
                '\\' if self.peek().is_some_and(|c| matches!(c, '$' | '}' | '\\' | '`')) => {
                    self.out.push(self.chars[self.at]);
                    self.at += 1;
                }
                '$' => {
                    let braces = self.peek() == Some('{');
                    let start = self.at;
                    self.at += usize::from(braces);
                    let name = self.name();
                    if name.is_empty() {
                        self.at = start;
                        self.out.push('$');
                        continue;
                    }
                    self.placeholder(&name, braces);
                }
                c => self.out.push(c),
            }
        }
    }

    fn placeholder(&mut self, name: &str, braces: bool) {
        let number: Option<usize> = name.parse().ok();
        let known = if number.is_none() { (self.vars)(name) } else { None };
        let start = self.out.len();
        match if braces { self.peek() } else { None } {
            Some(':') => {
                self.at += 1;
                let fields = self.fields.len();
                self.run(true);
                if let Some(v) = &known {
                    self.out.truncate(start);
                    self.fields.truncate(fields);
                    self.out.push_str(v);
                }
            }
            Some('/') => {
                self.at += 1;
                let (re, format, flags) = (self.part('/'), self.part('/'), self.part('}'));
                match number {
                    Some(n) => self.mirrors.push((start, n, re, format, flags)),
                    None => self.out.push_str(&transform(&known.unwrap_or_default(), &re, &format, &flags)),
                }
                return;
            }
            _ => {
                while braces && self.peek().is_some_and(|c| c != '}') {
                    self.at += 1;
                }
                self.at += usize::from(braces);
                self.out.push_str(&known.unwrap_or_default());
            }
        }
        if let Some(n) = number {
            self.fields.push((n, start..self.out.len()));
        }
    }
}

/// A `.sublime-snippet` file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnippetFile {
    pub content: String,
    pub trigger: String,
    pub scope: String,
    pub description: String,
}

impl SnippetFile {
    pub fn parse(text: &str) -> Option<SnippetFile> {
        let tokens = xml::tokenize(text);
        let get = |name| xml::element_text(&tokens, name);
        let content = get("content")?.replace("\r\n", "\n");
        // The first and last line break belong to the markup.
        let content = content.strip_prefix('\n').unwrap_or(&content);
        let content = content.strip_suffix('\n').unwrap_or(content);
        Some(SnippetFile {
            content: content.to_owned(),
            trigger: get("tabTrigger").unwrap_or_default(),
            scope: get("scope").unwrap_or_default(),
            description: get("description").unwrap_or_default(),
        })
    }

    pub fn to_value(&self) -> Value {
        Value::Array(
            [&self.content, &self.trigger, &self.scope, &self.description].map(|s| s.as_str().into()).into(),
        )
    }

    pub fn from_value(v: &Value) -> Option<SnippetFile> {
        let s = |i: usize| Some(v.items().get(i)?.as_str()?.to_owned());
        Some(SnippetFile { content: s(0)?, trigger: s(1)?, scope: s(2)?, description: s(3)? })
    }
}
