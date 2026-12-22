//! A forgiving tokenizer for the XML and HTML subsets Sublime uses
//! (property lists, snippets, minihtml).

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Open { name: String, attrs: Vec<(String, String)>, closed: bool },
    Close(String),
    Text(String),
}

pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let c = end.and_then(|e| match &rest[1..e] {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{A0}'),
            n => {
                let code = n.strip_prefix('#')?;
                let code = match code.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16),
                    None => code.parse(),
                };
                char::from_u32(code.ok()?)
            }
        });
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end.unwrap() + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn attributes(mut s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    loop {
        s = s.trim_start();
        let n = s.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(s.len());
        if n == 0 {
            return out;
        }
        let name = s[..n].to_owned();
        s = s[n..].trim_start();
        let mut value = String::new();
        if let Some(rest) = s.strip_prefix('=') {
            s = rest.trim_start();
            let end = match s.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    s = &s[1..];
                    s.find(q)
                }
                _ => s.find(char::is_whitespace),
            }
            .unwrap_or(s.len());
            value = unescape(&s[..end]);
            s = s[end..].strip_prefix(['"', '\'']).unwrap_or(&s[end..]);
        }
        out.push((name, value));
    }
}

/// End of a tag, ignoring `>` inside quoted attribute values.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    s.bytes().position(|b| {
        match (quote, b) {
            (None, b'>') => return true,
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), b) if q == b => quote = None,
            _ => {}
        }
        false
    })
}

pub fn tokenize(src: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        let lt = rest.find('<').unwrap_or(rest.len());
        if lt > 0 {
            out.push(Token::Text(unescape(&rest[..lt])));
            rest = &rest[lt..];
            continue;
        }
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |i| &r[i + 3..]);
        } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r.find("]]>").unwrap_or(r.len());
            out.push(Token::Text(r[..end].to_owned()));
            rest = r.get(end + 3..).unwrap_or("");
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = rest.find('>').map_or("", |i| &rest[i + 1..]);
        } else if let Some(end) = tag_end(rest) {
            let body = &rest[1..end];
            if let Some(name) = body.strip_prefix('/') {
                out.push(Token::Close(name.trim().to_owned()));
            } else {
                let closed = body.ends_with('/');
                let body = body.strip_suffix('/').unwrap_or(body);
                let n = body.find(char::is_whitespace).unwrap_or(body.len());
                let name = body[..n].to_owned();
                out.push(Token::Open { name, attrs: attributes(&body[n..]), closed });
            }
            rest = &rest[end + 1..];
        } else {
            out.push(Token::Text(rest.to_owned()));
            break;
        }
    }
    out
}

/// Text inside the first `<name>` element, e.g. for `.sublime-snippet`.
pub fn element_text(tokens: &[Token], name: &str) -> Option<String> {
    let start =
        tokens.iter().position(|t| matches!(t, Token::Open { name: n, closed: false, .. } if n == name))?;
    let mut out = String::new();
    for t in &tokens[start + 1..] {
        match t {
            Token::Close(n) if n == name => break,
            Token::Text(s) => out.push_str(s),
            _ => {}
        }
    }
    Some(out)
}
