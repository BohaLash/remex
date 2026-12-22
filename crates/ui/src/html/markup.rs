//! Splits HTML into tags and text.

#[derive(Debug, PartialEq)]
pub enum Token<'a> {
    Open(&'a str, Vec<(&'a str, &'a str)>, bool),
    Close(&'a str),
    Text(&'a str),
}

pub fn tokens(s: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        if i > 0 {
            out.push(Token::Text(&rest[..i]));
        }
        rest = &rest[i..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
            continue;
        }
        let Some(e) = rest.find('>') else {
            out.push(Token::Text(rest));
            return out;
        };
        let tag = &rest[1..e];
        rest = &rest[e + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            out.push(Token::Close(name.trim()));
            continue;
        }
        let alone = tag.ends_with('/');
        let tag = tag.trim_end_matches('/');
        let (name, mut attrs) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let mut list = Vec::new();
        while let Some((key, after)) = attrs.trim_start().split_once('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let (value, left) = match quote {
                Some(q) => after[1..].split_once(q).unwrap_or((&after[1..], "")),
                None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
            };
            list.push((key.trim(), value));
            attrs = left;
        }
        out.push(Token::Open(name, list, alone));
        if name == "style" {
            let end = rest.find("</style").unwrap_or(rest.len());
            out.push(Token::Text(&rest[..end]));
            rest = &rest[end..];
        }
    }
    if !rest.is_empty() {
        out.push(Token::Text(rest));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_markup() {
        let t = tokens("a<b class='x y' id=z>c</b><br/><style>p { color: red }</style>");
        assert_eq!(t[1], Token::Open("b", vec![("class", "x y"), ("id", "z")], false));
        assert_eq!(t[3], Token::Close("b"));
        assert_eq!(t[4], Token::Open("br", vec![], true));
    }
}
