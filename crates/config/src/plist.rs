//! XML property lists (`.tmTheme`, `.tmLanguage`, `.tmPreferences`).

use crate::value::{Map, Value};
use crate::xml::{Token, tokenize};

pub fn parse(src: &str) -> Option<Value> {
    let tokens = tokenize(src);
    let start = tokens.iter().position(|t| matches!(t, Token::Open { name, .. } if name == "plist"))?;
    let mut pos = start + 1;
    value(&tokens, &mut pos)
}

/// Skips whitespace between elements.
fn skip(t: &[Token], pos: &mut usize) {
    while matches!(t.get(*pos), Some(Token::Text(_))) {
        *pos += 1;
    }
}

fn text(t: &[Token], pos: &mut usize) -> String {
    let mut out = String::new();
    while let Some(tok) = t.get(*pos) {
        *pos += 1;
        match tok {
            Token::Text(s) => out.push_str(s),
            _ => break,
        }
    }
    out
}

fn value(t: &[Token], pos: &mut usize) -> Option<Value> {
    skip(t, pos);
    let Token::Open { name, closed, .. } = t.get(*pos)? else { return None };
    *pos += 1;
    if *closed {
        return Some(match name.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "dict" => Value::Object(Map::new()),
            "array" => Value::Array(vec![]),
            _ => Value::Str(String::new()),
        });
    }
    Some(match name.as_str() {
        "dict" => {
            let mut map = Map::new();
            loop {
                skip(t, pos);
                match t.get(*pos)? {
                    Token::Open { name, closed, .. } if name == "key" => {
                        *pos += 1;
                        let key = if *closed { String::new() } else { text(t, pos) };
                        let v = value(t, pos)?;
                        map.insert(key, v);
                    }
                    Token::Close(_) => break,
                    _ => return None,
                }
            }
            *pos += 1;
            Value::Object(map)
        }
        "array" => {
            let mut items = Vec::new();
            loop {
                skip(t, pos);
                if let Token::Close(_) = t.get(*pos)? {
                    break;
                }
                items.push(value(t, pos)?);
            }
            *pos += 1;
            Value::Array(items)
        }
        kind => {
            let s = text(t, pos);
            match kind {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "integer" => s.trim().parse().map(Value::Int).unwrap_or(Value::Null),
                "real" => s.trim().parse().map(Value::Float).unwrap_or(Value::Null),
                _ => Value::Str(s),
            }
        }
    })
}
