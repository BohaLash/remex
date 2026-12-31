//! The YAML subset found in `.sublime-syntax` files: block and flow
//! collections, all scalar styles, comments, anchors, aliases and merge keys.
//! Tags are ignored; complex keys (`? key`) are rejected.

use crate::value::{Map, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at line {}", self.message, self.line)
    }
}

impl std::error::Error for ParseError {}

/// What is wrong and where. It costs nothing to make, as many are only made to
/// find out that something is not a key.
#[derive(Clone, Copy)]
struct Fail(&'static str, usize);

type Res<T> = Result<T, Fail>;

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    anchors: Vec<(String, Value)>,
    depth: usize,
}

pub fn parse(text: &str) -> Result<Value, ParseError> {
    let text = text.trim_start_matches('\u{FEFF}');
    document(text).map_err(|Fail(message, at)| {
        let line = text.as_bytes()[..at].iter().filter(|&&b| b == b'\n').count() + 1;
        ParseError { message: message.to_owned(), line }
    })
}

fn document(text: &str) -> Res<Value> {
    let mut p = Parser { src: text.as_bytes(), pos: 0, anchors: vec![], depth: 0 };
    p.next_content();
    while p.peek() == b'%' {
        p.skip_line();
        p.next_content();
    }
    if p.marker(b"---") {
        p.pos += 3;
    }
    let v = p.block_node(-1)?;
    p.next_content();
    if p.pos < p.src.len() && !p.marker(b"...") && !p.marker(b"---") {
        return Err(p.err("unexpected content"));
    }
    Ok(v)
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn is_break(b: u8) -> bool {
    matches!(b, b'\n' | b'\r' | 0)
}

/// Resolves an unquoted scalar with the YAML 1.2 core schema.
fn resolve(s: &str) -> Value {
    match s {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    if s.as_bytes()[0].is_ascii_digit() || matches!(s.as_bytes()[0], b'-' | b'+' | b'.') {
        // Only round-tripping numbers, so that `007` or `1.10` stay text.
        if let Ok(i) = s.parse::<i64>()
            && i.to_string() == s
        {
            return Value::Int(i);
        }
        if let Ok(f) = s.parse::<f64>()
            && f.to_string() == s
        {
            return Value::Float(f);
        }
    }
    Value::Str(s.to_owned())
}

impl Parser<'_> {
    fn err(&self, message: &'static str) -> Fail {
        Fail(message, self.pos.min(self.src.len()))
    }

    /// Current byte, or 0 at the end.
    fn peek(&self) -> u8 {
        self.at(0)
    }

    fn at(&self, n: usize) -> u8 {
        self.src.get(self.pos + n).copied().unwrap_or(0)
    }

    fn done(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn column(&self) -> i32 {
        self.src[..self.pos].iter().rev().take_while(|&&b| b != b'\n').count() as i32
    }

    fn marker(&self, m: &[u8]) -> bool {
        self.src[self.pos..].starts_with(m)
            && (self.pos == 0 || self.src[self.pos - 1] == b'\n')
            && (is_break(self.at(3)) || is_space(self.at(3)))
    }

    fn skip_line(&mut self) {
        while !self.done() && self.peek() != b'\n' {
            self.pos += 1;
        }
    }

    fn skip_spaces(&mut self) {
        while is_space(self.peek()) {
            self.pos += 1;
        }
    }

    /// Moves to the next token, skipping blank lines and comments.
    fn next_content(&mut self) {
        while !self.done() {
            match self.peek() {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                b'#' => self.skip_line(),
                _ => break,
            }
        }
    }

    /// True if only a comment or nothing is left on this line.
    fn line_done(&mut self) -> bool {
        self.skip_spaces();
        self.done() || is_break(self.peek()) || self.peek() == b'#'
    }

    fn is_seq_item(&self) -> bool {
        self.peek() == b'-' && (is_space(self.at(1)) || is_break(self.at(1)))
    }

    fn at_doc_end(&self) -> bool {
        self.done() || self.marker(b"---") || self.marker(b"...")
    }

    fn enter(&mut self) -> Res<()> {
        self.depth += 1;
        if self.depth > 200 { Err(self.err("nested too deeply")) } else { Ok(()) }
    }

    /// Parses the node that belongs to a parent at column `parent`.
    fn block_node(&mut self, parent: i32) -> Res<Value> {
        self.next_content();
        if self.at_doc_end() || self.column() <= parent {
            return Ok(Value::Null);
        }
        self.enter()?;
        let v = self.node(parent)?;
        self.depth -= 1;
        Ok(v)
    }

    fn node(&mut self, parent: i32) -> Res<Value> {
        if self.is_seq_item() {
            return self.block_seq();
        }
        if self.peek() == b'?' && is_space(self.at(1)) {
            return Err(self.err("complex mapping keys are not supported"));
        }
        if self.is_mapping_key() {
            return self.block_map();
        }
        self.inline_value(parent)
    }

    /// Looks ahead on the current line for `key:`.
    fn is_mapping_key(&mut self) -> bool {
        let save = self.pos;
        let hit = self.key().is_ok();
        self.pos = save;
        hit
    }

    /// Reads a key including its colon.
    fn key(&mut self) -> Res<String> {
        if self.peek() == b'&' {
            let save = self.pos;
            self.word();
            if self.line_done() {
                self.pos = save;
                return Err(self.err("not a key"));
            }
        }
        let key = match self.peek() {
            b'"' | b'\'' => {
                let line_end = self.src[self.pos..].iter().position(|&b| b == b'\n');
                let start = self.pos;
                let k = self.quoted()?;
                if line_end.is_some_and(|e| self.pos > start + e) {
                    return Err(self.err("multi-line key"));
                }
                self.skip_spaces();
                k
            }
            b'[' | b'{' | b'|' | b'>' | b'#' | b'%' | b'@' | b'`' => return Err(self.err("not a key")),
            _ => {
                let start = self.pos;
                loop {
                    let b = self.peek();
                    if self.done()
                        || is_break(b)
                        || (b == b'#' && self.pos > start && is_space(self.src[self.pos - 1]))
                    {
                        return Err(self.err("expected ':'"));
                    }
                    if b == b':' && (is_space(self.at(1)) || is_break(self.at(1))) {
                        break;
                    }
                    self.pos += 1;
                }
                String::from_utf8_lossy(&self.src[start..self.pos]).trim_end().to_owned()
            }
        };
        if self.peek() != b':' || !(is_space(self.at(1)) || is_break(self.at(1))) {
            return Err(self.err("expected ':'"));
        }
        self.pos += 1;
        Ok(key)
    }

    fn block_map(&mut self) -> Res<Value> {
        let col = self.column();
        let mut map = Map::new();
        let mut merges = Vec::new();
        loop {
            let key = self.key()?;
            let value = if self.line_done() {
                self.next_content();
                if !self.at_doc_end() && self.column() == col && self.is_seq_item() {
                    self.enter()?;
                    let v = self.block_seq()?;
                    self.depth -= 1;
                    v
                } else {
                    self.block_node(col)?
                }
            } else {
                self.inline_value(col)?
            };
            if key == "<<" {
                merges.push(value);
            } else {
                map.insert(key, value);
            }
            self.next_content();
            if self.at_doc_end() || self.column() < col {
                break;
            }
            if self.column() > col {
                return Err(self.err("bad indentation"));
            }
        }
        for m in merges {
            let sources = match m {
                Value::Array(a) => a,
                v => vec![v],
            };
            for source in sources.into_iter().filter_map(Value::into_object) {
                for (k, v) in source.0 {
                    if !map.contains_key(&k) {
                        map.insert(k, v);
                    }
                }
            }
        }
        Ok(Value::Object(map))
    }

    fn block_seq(&mut self) -> Res<Value> {
        let col = self.column();
        let mut items = Vec::new();
        while !self.at_doc_end() && self.column() == col && self.is_seq_item() {
            self.pos += 1;
            items.push(self.block_node(col)?);
            self.next_content();
        }
        if !self.at_doc_end() && self.column() > col {
            return Err(self.err("bad indentation"));
        }
        Ok(Value::Array(items))
    }

    fn word(&mut self) -> String {
        self.pos += 1;
        let start = self.pos;
        while !self.done()
            && !is_space(self.peek())
            && !is_break(self.peek())
            && !b",[]{}".contains(&self.peek())
        {
            self.pos += 1;
        }
        String::from_utf8_lossy(&self.src[start..self.pos]).into_owned()
    }

    /// A value that starts on the current line.
    fn inline_value(&mut self, parent: i32) -> Res<Value> {
        match self.peek() {
            b'&' => {
                let name = self.word();
                let v = if self.line_done() { self.block_node(parent)? } else { self.inline_value(parent)? };
                self.anchors.push((name, v.clone()));
                Ok(v)
            }
            b'!' => {
                self.word();
                if self.line_done() { self.block_node(parent) } else { self.inline_value(parent) }
            }
            b'|' | b'>' => self.block_scalar(parent),
            b'[' | b'{' => {
                let v = self.flow()?;
                self.expect_line_end()?;
                Ok(v)
            }
            b'"' | b'\'' => {
                let v = self.quoted()?;
                self.expect_line_end()?;
                Ok(Value::Str(v))
            }
            b'*' => self.alias(),
            b'%' | b'@' | b'`' => Err(self.err("reserved character")),
            _ => Ok(resolve(&self.plain(parent))),
        }
    }

    fn expect_line_end(&mut self) -> Res<()> {
        if self.line_done() { Ok(()) } else { Err(self.err("unexpected text after value")) }
    }

    fn alias(&mut self) -> Res<Value> {
        let name = self.word();
        let v = self.anchors.iter().rev().find(|(n, _)| *n == name).map(|a| a.1.clone());
        v.ok_or_else(|| self.err("unknown alias"))
    }

    /// Unquoted scalar; continues on following lines indented past `parent`.
    fn plain(&mut self, parent: i32) -> String {
        let mut out = String::new();
        loop {
            let start = self.pos;
            while !self.done() && !is_break(self.peek()) {
                let b = self.peek();
                if (b == b'#' && self.pos > start && is_space(self.src[self.pos - 1]))
                    || (b == b':' && (is_space(self.at(1)) || is_break(self.at(1))))
                {
                    break;
                }
                self.pos += 1;
            }
            out.push_str(String::from_utf8_lossy(&self.src[start..self.pos]).trim_end());
            if !is_break(self.peek()) {
                return out;
            }
            let save = self.pos;
            let mut breaks = 0;
            while matches!(self.peek(), b' ' | b'\t' | b'\n' | b'\r') {
                breaks += (self.peek() == b'\n') as usize;
                self.pos += 1;
            }
            if self.at_doc_end() || self.column() <= parent || self.peek() == b'#' {
                self.pos = save;
                return out;
            }
            if breaks > 1 {
                out.extend(std::iter::repeat_n('\n', breaks - 1));
            } else {
                out.push(' ');
            }
        }
    }

    fn block_scalar(&mut self, parent: i32) -> Res<Value> {
        let folded = self.peek() == b'>';
        self.pos += 1;
        let (mut chomp, mut indent) = (b' ', None);
        loop {
            match self.peek() {
                b @ (b'+' | b'-') => chomp = b,
                b @ b'1'..=b'9' => indent = Some(parent.max(0) as usize + (b - b'0') as usize),
                _ => break,
            }
            self.pos += 1;
        }
        self.expect_line_end()?;
        self.skip_line();
        self.pos += 1;

        let mut lines: Vec<String> = Vec::new();
        while !self.done() {
            let start = self.pos;
            self.skip_line();
            let line = String::from_utf8_lossy(&self.src[start..self.pos.min(self.src.len())]);
            let line = line.strip_suffix('\r').unwrap_or(&line);
            let spaces = line.bytes().take_while(|&b| b == b' ').count();
            if spaces == line.len() {
                lines.push(indent.and_then(|i| line.get(i..)).unwrap_or("").to_owned());
            } else {
                let i = *indent.get_or_insert(spaces);
                if spaces < i || spaces as i32 <= parent {
                    self.pos = start;
                    break;
                }
                lines.push(line[i..].to_owned());
            }
            self.pos += 1;
        }
        self.pos = self.pos.min(self.src.len());

        let mut trailing = 0;
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
            trailing += 1;
        }
        let mut out = String::new();
        if folded {
            let mut blank = 0;
            let mut prev_more: Option<bool> = None;
            for l in &lines {
                if l.is_empty() {
                    blank += 1;
                    continue;
                }
                let more = l.starts_with([' ', '\t']);
                if let Some(pm) = prev_more {
                    if pm || more {
                        out.extend(std::iter::repeat_n('\n', blank + 1));
                    } else if blank > 0 {
                        out.extend(std::iter::repeat_n('\n', blank));
                    } else {
                        out.push(' ');
                    }
                } else {
                    out.extend(std::iter::repeat_n('\n', blank));
                }
                blank = 0;
                prev_more = Some(more);
                out.push_str(l);
            }
        } else {
            out = lines.join("\n");
        }
        match chomp {
            b'-' => {}
            b'+' => {
                let n = trailing + !lines.is_empty() as usize;
                out.extend(std::iter::repeat_n('\n', n));
            }
            _ if !lines.is_empty() => out.push('\n'),
            _ => {}
        }
        Ok(Value::Str(out))
    }

    fn quoted(&mut self) -> Res<String> {
        let q = self.peek();
        self.pos += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            if self.done() {
                return Err(self.err("unterminated string"));
            }
            let b = self.peek();
            self.pos += 1;
            match b {
                b'\'' if q == b'\'' && self.peek() == b'\'' => {
                    self.pos += 1;
                    out.push(b'\'');
                }
                b if b == q => break,
                b'\\' if q == b'"' => self.escape(&mut out)?,
                b'\n' | b'\r' => {
                    while out.last().is_some_and(|&b| is_space(b)) {
                        out.pop();
                    }
                    let mut breaks = (b == b'\n') as usize;
                    while matches!(self.peek(), b' ' | b'\t' | b'\n' | b'\r') && !self.done() {
                        breaks += (self.peek() == b'\n') as usize;
                        self.pos += 1;
                    }
                    if breaks > 1 {
                        out.extend(std::iter::repeat_n(b'\n', breaks - 1));
                    } else {
                        out.push(b' ');
                    }
                }
                b => out.push(b),
            }
        }
        String::from_utf8(out).map_err(|_| self.err("invalid UTF-8"))
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Res<()> {
        let e = self.peek();
        self.pos += 1;
        let hex = |p: &mut Self, n: usize| -> Res<char> {
            let s = p.src.get(p.pos..p.pos + n).and_then(|s| std::str::from_utf8(s).ok());
            p.pos += n;
            s.and_then(|s| u32::from_str_radix(s, 16).ok())
                .and_then(char::from_u32)
                .ok_or_else(|| p.err("invalid escape"))
        };
        let c = match e {
            b'0' => '\0',
            b'a' => '\x07',
            b'b' => '\x08',
            b't' | b'\t' => '\t',
            b'n' => '\n',
            b'v' => '\x0B',
            b'f' => '\x0C',
            b'r' => '\r',
            b'e' => '\x1B',
            b' ' | b'"' | b'/' | b'\\' => e as char,
            b'_' => '\u{A0}',
            b'N' => '\u{85}',
            b'L' => '\u{2028}',
            b'P' => '\u{2029}',
            b'x' => hex(self, 2)?,
            b'u' => hex(self, 4)?,
            b'U' => hex(self, 8)?,
            b'\n' => {
                self.skip_spaces();
                return Ok(());
            }
            _ => return Err(self.err("unknown escape")),
        };
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        Ok(())
    }

    fn flow(&mut self) -> Res<Value> {
        self.enter()?;
        let v = match self.peek() {
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.next_content();
                    if self.peek() == b']' {
                        break;
                    }
                    let item = self.flow()?;
                    self.next_content();
                    if self.peek() == b':' {
                        self.pos += 1;
                        self.next_content();
                        let mut m = Map::new();
                        m.insert(item.to_text().unwrap_or_default(), self.flow()?);
                        items.push(Value::Object(m));
                    } else {
                        items.push(item);
                    }
                    self.flow_separator(b']')?;
                }
                self.pos += 1;
                Value::Array(items)
            }
            b'{' => {
                self.pos += 1;
                let mut map = Map::new();
                loop {
                    self.next_content();
                    if self.peek() == b'}' {
                        break;
                    }
                    let key = self.flow()?.to_text().unwrap_or_default();
                    self.next_content();
                    let mut value = Value::Null;
                    if self.peek() == b':' {
                        self.pos += 1;
                        self.next_content();
                        if !matches!(self.peek(), b',' | b'}') {
                            value = self.flow()?;
                        }
                    }
                    map.insert(key, value);
                    self.flow_separator(b'}')?;
                }
                self.pos += 1;
                Value::Object(map)
            }
            b'"' | b'\'' => Value::Str(self.quoted()?),
            b'*' => self.alias()?,
            b'&' => {
                let name = self.word();
                self.next_content();
                let v = self.flow()?;
                self.anchors.push((name, v.clone()));
                v
            }
            b'!' => {
                self.word();
                self.next_content();
                self.flow()?
            }
            0 => return Err(self.err("unterminated flow collection")),
            _ => {
                let start = self.pos;
                while !self.done() && !b",[]{}\n\r".contains(&self.peek()) {
                    let b = self.peek();
                    if (b == b':'
                        && (is_space(self.at(1)) || is_break(self.at(1)) || b",[]{}".contains(&self.at(1))))
                        || (b == b'#' && self.pos > start && is_space(self.src[self.pos - 1]))
                    {
                        break;
                    }
                    self.pos += 1;
                }
                if self.pos == start {
                    return Err(self.err("unexpected character"));
                }
                resolve(String::from_utf8_lossy(&self.src[start..self.pos]).trim())
            }
        };
        self.depth -= 1;
        Ok(v)
    }

    fn flow_separator(&mut self, close: u8) -> Res<()> {
        self.next_content();
        match self.peek() {
            b',' => self.pos += 1,
            b if b == close => {}
            _ => return Err(self.err("expected ',' or a closing bracket")),
        }
        Ok(())
    }
}
