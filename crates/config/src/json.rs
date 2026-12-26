//! JSON as people write it in settings: comments and trailing commas are allowed.

use crate::value::{Map, Value};
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at line {}, column {}", self.message, self.line, self.column)
    }
}

impl std::error::Error for ParseError {}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    depth: usize,
}

type Res<T> = Result<T, ParseError>;

pub fn parse(src: &str) -> Res<Value> {
    let mut p = Parser { src: src.trim_start_matches('\u{FEFF}').as_bytes(), pos: 0, depth: 0 };
    p.space()?;
    if p.pos == p.src.len() {
        return Ok(Value::Null);
    }
    let v = p.value()?;
    p.space()?;
    if p.pos < p.src.len() {
        return Err(p.err("unexpected text after the value"));
    }
    Ok(v)
}

impl Parser<'_> {
    fn err(&self, message: &str) -> ParseError {
        let before = &self.src[..self.pos.min(self.src.len())];
        let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
        let column = before.iter().rev().take_while(|&&b| b != b'\n').count() + 1;
        ParseError { message: message.to_owned(), line, column }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn space(&mut self) -> Res<()> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                Some(b'/') if self.src.get(self.pos + 1) == Some(&b'/') => {
                    while self.peek().is_some_and(|b| b != b'\n') {
                        self.pos += 1;
                    }
                }
                Some(b'/') if self.src.get(self.pos + 1) == Some(&b'*') => {
                    let rest = &self.src[self.pos + 2..];
                    let end = rest.windows(2).position(|w| w == b"*/");
                    self.pos += end.ok_or_else(|| self.err("unterminated comment"))? + 4;
                }
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self) -> Res<Value> {
        self.depth += 1;
        if self.depth > 256 {
            return Err(self.err("nested too deeply"));
        }
        let v = match self.peek() {
            Some(b'{') => {
                let mut map = Map::new();
                self.members(b'}', &mut |p| {
                    let (k, v) = p.member()?;
                    map.insert(k, v);
                    Ok(())
                })?;
                Value::Object(map)
            }
            Some(b'[') => {
                let mut items = Vec::new();
                self.members(b']', &mut |p| {
                    items.push(p.value()?);
                    Ok(())
                })?;
                Value::Array(items)
            }
            Some(b'"') => Value::Str(self.string()?),
            Some(b'-' | b'+' | b'0'..=b'9' | b'.') => self.number()?,
            Some(b't') => self.word("true", Value::Bool(true))?,
            Some(b'f') => self.word("false", Value::Bool(false))?,
            Some(b'n') => self.word("null", Value::Null)?,
            // Python writes these.
            Some(b'N') => self.word("NaN", Value::Float(f64::NAN))?,
            Some(b'I') => self.word("Infinity", Value::Float(f64::INFINITY))?,
            Some(_) => return Err(self.err("unexpected character")),
            None => return Err(self.err("unexpected end of file")),
        };
        self.depth -= 1;
        Ok(v)
    }

    fn word(&mut self, word: &str, v: Value) -> Res<Value> {
        if !self.src[self.pos..].starts_with(word.as_bytes()) {
            return Err(self.err("unexpected character"));
        }
        self.pos += word.len();
        Ok(v)
    }

    /// A key and the colon after it.
    fn key(&mut self) -> Res<String> {
        if self.peek() != Some(b'"') {
            return Err(self.err("expected a string key"));
        }
        let key = self.string()?;
        self.space()?;
        if self.peek() != Some(b':') {
            return Err(self.err("expected ':'"));
        }
        self.pos += 1;
        self.space()?;
        Ok(key)
    }

    fn member(&mut self) -> Res<(String, Value)> {
        Ok((self.key()?, self.value()?))
    }

    fn members(&mut self, close: u8, item: &mut dyn FnMut(&mut Self) -> Res<()>) -> Res<()> {
        self.pos += 1;
        loop {
            self.space()?;
            if self.peek() == Some(close) {
                self.pos += 1;
                return Ok(());
            }
            item(self)?;
            self.space()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b) if b == close => {}
                _ => return Err(self.err("expected ',' or a closing bracket")),
            }
        }
    }

    fn number(&mut self) -> Res<Value> {
        let start = self.pos;
        while self.peek().is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.')) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
        if let Ok(i) = text.parse::<i64>() {
            return Ok(Value::Int(i));
        }
        text.parse::<f64>().map(Value::Float).map_err(|_| self.err("invalid number"))
    }

    fn string(&mut self) -> Res<String> {
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            let Some(b) = self.peek() else { return Err(self.err("unterminated string")) };
            self.pos += 1;
            match b {
                b'"' => break,
                b'\\' => {
                    let e = self.peek().ok_or_else(|| self.err("unterminated string"))?;
                    self.pos += 1;
                    let c = match e {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\x08',
                        b'f' => '\x0C',
                        b'"' | b'\\' | b'/' => e as char,
                        b'u' => {
                            let mut u = self.hex4()?;
                            if (0xD800..0xDC00).contains(&u) && self.src[self.pos..].starts_with(b"\\u") {
                                self.pos += 2;
                                u = 0x10000 + ((u - 0xD800) << 10) + self.hex4()?.wrapping_sub(0xDC00);
                            }
                            char::from_u32(u).unwrap_or('\u{FFFD}')
                        }
                        // Unknown escapes are kept, e.g. unescaped regexes.
                        _ => {
                            out.push(b'\\');
                            self.pos -= 1;
                            continue;
                        }
                    };
                    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                b => out.push(b),
            }
        }
        String::from_utf8(out).map_err(|_| self.err("invalid UTF-8"))
    }

    fn hex4(&mut self) -> Res<u32> {
        let hex = self.src.get(self.pos..self.pos + 4).and_then(|h| std::str::from_utf8(h).ok());
        let v = hex.and_then(|h| u32::from_str_radix(h, 16).ok());
        self.pos += 4;
        v.ok_or_else(|| self.err("invalid \\u escape"))
    }
}

pub fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Serializes a value; `indent` is `None` for the compact form.
fn write(v: &Value, indent: Option<usize>, sorted: bool, out: &mut String) {
    let line = |out: &mut String, depth: Option<usize>| {
        if let Some(d) = depth {
            out.push('\n');
            out.extend(std::iter::repeat_n('\t', d));
        }
    };
    let inner = indent.map(|d| d + 1);
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => write!(out, "{b}").unwrap(),
        Value::Int(i) => write!(out, "{i}").unwrap(),
        Value::Float(f) if f.is_finite() => write!(out, "{f:?}").unwrap(),
        // As Python writes them.
        Value::Float(f) if f.is_nan() => out.push_str("NaN"),
        Value::Float(f) => out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" }),
        Value::Str(s) => write_string(s, out),
        Value::Array(a) if a.is_empty() => out.push_str("[]"),
        Value::Object(m) if m.is_empty() => out.push_str("{}"),
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                line(out, inner);
                write(v, inner, sorted, out);
            }
            line(out, indent);
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            let mut entries: Vec<(&str, &Value)> = m.iter().collect();
            if sorted {
                entries.sort_by_key(|e| e.0);
            }
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                line(out, inner);
                write_string(k, out);
                out.push_str(if indent.is_some() { ": " } else { ":" });
                write(v, inner, sorted, out);
            }
            line(out, indent);
            out.push('}');
        }
    }
}

pub fn to_string(v: &Value) -> String {
    let mut s = String::new();
    write(v, None, false, &mut s);
    s
}

/// With the keys of all objects in alphabetical order.
pub fn to_sorted_string(v: &Value) -> String {
    let mut s = String::new();
    write(v, None, true, &mut s);
    s
}

pub fn to_string_pretty(v: &Value) -> String {
    let mut s = String::new();
    write(v, Some(0), false, &mut s);
    s.push('\n');
    s
}

/// Lines and columns, both from 0, of what the objects in a list have at a
/// key. The list is at a top-level key.
pub fn places_in_list(src: &str, list: &str, key: &str) -> Res<Vec<Option<(usize, usize)>>> {
    let src = src.trim_start_matches('\u{FEFF}');
    let mut p = Parser { src: src.as_bytes(), pos: 0, depth: 0 };
    p.space()?;
    let mut starts = Vec::new();
    if p.peek() == Some(b'{') {
        p.members(b'}', &mut |p| {
            if p.key()? != list || p.peek() != Some(b'[') {
                return p.value().map(drop);
            }
            starts.clear();
            p.members(b']', &mut |p| {
                let mut start = None;
                if p.peek() != Some(b'{') {
                    p.value()?;
                } else {
                    p.members(b'}', &mut |p| {
                        if p.key()? == key {
                            start = Some(p.pos);
                        }
                        p.value().map(drop)
                    })?;
                }
                starts.push(start);
                Ok(())
            })
        })?;
    }
    let (mut line, mut begin, mut at) = (0, 0, 0);
    let place = |start: Option<usize>| {
        let start = start?;
        for i in at..start {
            if src.as_bytes()[i] == b'\n' {
                (line, begin) = (line + 1, i + 1);
            }
        }
        at = start;
        Some((line, start - begin))
    };
    Ok(starts.into_iter().map(place).collect())
}

/// Sets (or with `None` removes) a top-level key in the source text of an
/// object while keeping comments and formatting everywhere else.
pub fn set_key(src: &str, key: &str, value: Option<&Value>) -> Res<String> {
    let mut p = Parser { src: src.as_bytes(), pos: 0, depth: 0 };
    p.space()?;
    if p.pos == src.len() {
        let mut m = Map::new();
        if let Some(v) = value {
            m.insert(key, v.clone());
        }
        return Ok(to_string_pretty(&Value::Object(m)));
    }
    if p.peek() != Some(b'{') {
        return Err(p.err("expected an object"));
    }
    let open = p.pos + 1;
    let mut hit = None;
    let mut last_end = None;
    p.members(b'}', &mut |p| {
        let start = p.pos;
        let k = p.string()?;
        p.space()?;
        if p.peek() != Some(b':') {
            return Err(p.err("expected ':'"));
        }
        p.pos += 1;
        p.space()?;
        let value_start = p.pos;
        p.value()?;
        if k == key {
            hit = Some((start, value_start, p.pos));
        }
        last_end = Some(p.pos);
        Ok(())
    })?;
    let mut text = String::new();
    if let Some(v) = value {
        write(v, Some(1), false, &mut text);
    }
    let mut out = src.to_owned();
    match (hit, value) {
        (Some((_, vs, ve)), Some(_)) => out.replace_range(vs..ve, &text),
        (Some((start, _, end)), None) => {
            let tail = src[end..].trim_start_matches([' ', '\t']);
            let mut end = src.len() - tail.len();
            if tail.starts_with(',') {
                end += 1;
            }
            let line = src[..start].rfind('\n').map_or(0, |i| i + 1);
            let start = if src[line..start].trim().is_empty() && src[end..].starts_with('\n') {
                line.saturating_sub(1)
            } else {
                start
            };
            out.replace_range(start..end, "");
        }
        (None, Some(_)) => {
            let mut entry = String::from("\n\t");
            write_string(key, &mut entry);
            entry.push_str(": ");
            entry.push_str(&text);
            match last_end {
                Some(end) => {
                    entry.insert(0, ',');
                    out.insert_str(end, &entry);
                }
                None => {
                    if !src[open..].starts_with('\n') {
                        entry.push('\n');
                    }
                    out.insert_str(open, &entry);
                }
            }
        }
        (None, None) => {}
    }
    Ok(out)
}
