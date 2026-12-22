//! The small part of HTML and CSS that popups of plugins use.

use crate::paint::{Painter, clusters};
use crate::scene::{FontId, FontSpec, Rect};
use remex_theme::{Color, ColorScheme};

#[derive(Clone, Debug)]
struct Look {
    color: Color,
    background: Option<Color>,
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    mono: bool,
    href: Option<String>,
    pre: bool,
    indent: f32,
    hidden: bool,
}

struct Piece {
    x: f32,
    y: f32,
    w: f32,
    text: String,
    font: FontId,
    look: Look,
}

pub struct Doc {
    pub width: f32,
    pub height: f32,
    pub background: Option<Color>,
    pieces: Vec<Piece>,
}

#[derive(Debug, PartialEq)]
enum Token<'a> {
    Open(&'a str, Vec<(&'a str, &'a str)>, bool),
    Close(&'a str),
    Text(&'a str),
}

fn tokens(s: &str) -> Vec<Token<'_>> {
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

struct Rule {
    /// Tag, class or id of the last part of the selector.
    selector: String,
    props: Vec<(String, String)>,
}

fn declarations(s: &str) -> Vec<(String, String)> {
    s.split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

fn parse_css(s: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    for block in s.split('}') {
        let Some((selectors, body)) = block.split_once('{') else { continue };
        for sel in selectors.split(',') {
            let last = sel.split_whitespace().next_back().unwrap_or("");
            out.push(Rule { selector: last.to_owned(), props: declarations(body) });
        }
    }
    out
}

impl Rule {
    fn matches(&self, tag: &str, class: &str, id: &str) -> bool {
        let s = &self.selector[..];
        match s.split_once(['.', '#']) {
            Some((t, name)) => {
                let by_id = s.as_bytes()[t.len()] == b'#';
                (t.is_empty() || t == tag)
                    && if by_id { id == name } else { class.split(' ').any(|c| c == name) }
            }
            None => s == tag,
        }
    }
}

fn length(v: &str, size: f32) -> Option<f32> {
    let n = |s: &str| s.trim().parse::<f32>().ok();
    if let Some(x) = v.strip_suffix("rem") {
        return Some(n(x)? * 12.0);
    }
    if let Some(x) = v.strip_suffix("em") {
        return Some(n(x)? * size);
    }
    if let Some(x) = v.strip_suffix('%') {
        return Some(n(x)? / 100.0 * size);
    }
    n(v.trim_end_matches("px").trim_end_matches("pt"))
}

fn apply(l: &mut Look, props: &[(String, String)], scheme: &ColorScheme) {
    for (k, v) in props {
        match k.as_str() {
            "color" => l.color = Color::eval(v, scheme.vars()).unwrap_or(l.color),
            "background-color" | "background" => {
                l.background = Color::eval(v, scheme.vars()).or(l.background)
            }
            "font-size" => l.size = length(v, l.size).unwrap_or(l.size),
            "font-weight" => l.bold = v == "bold" || v.parse().is_ok_and(|n: i32| n >= 600),
            "font-style" => l.italic = v == "italic",
            "font-family" => l.mono = v.contains("mono"),
            "text-decoration" => l.underline = v.contains("underline"),
            "display" => l.hidden = v == "none",
            "padding-left" | "margin-left" => l.indent += length(v, l.size).unwrap_or(0.0),
            _ => {}
        }
    }
}

const BLOCKS: &[&str] =
    &["div", "p", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "pre", "body", "html", "blockquote"];

pub fn layout(p: &Painter, source: &str, scheme: &ColorScheme, mono: &str, size: f32, width: f32) -> Doc {
    let mut rules: Vec<Rule> = Vec::new();
    let base = Look {
        color: scheme.foreground(),
        background: None,
        size: size.min(13.0),
        bold: false,
        italic: false,
        underline: false,
        mono: false,
        href: None,
        pre: false,
        indent: 0.0,
        hidden: false,
    };
    let mut stack: Vec<(String, Look)> = vec![(String::new(), base)];
    let mut doc = Doc { width: 0.0, height: 0.0, background: None, pieces: vec![] };
    let (mut x, mut y, mut tallest) = (0.0f32, 0.0f32, 0.0f32);
    let mut space = false;
    let mut in_style = false;
    let break_line = |x: &mut f32, y: &mut f32, tallest: &mut f32, indent: f32, force: f32| {
        *y += tallest.max(force);
        (*x, *tallest) = (indent, 0.0);
    };
    for t in tokens(source) {
        let look = stack.last().expect("never empty").1.clone();
        match t {
            Token::Open("style", ..) => in_style = true,
            Token::Close("style") => in_style = false,
            Token::Text(css) if in_style => rules.extend(parse_css(css)),
            Token::Open("br", ..) => break_line(&mut x, &mut y, &mut tallest, look.indent, look.size * 1.4),
            Token::Open(name, attrs, alone) => {
                let get = |k: &str| attrs.iter().find(|a| a.0 == k).map_or("", |a| a.1);
                let mut l = look;
                if name != "span" {
                    l.background = l.background.filter(|_| !BLOCKS.contains(&name));
                }
                match name {
                    "b" | "strong" => l.bold = true,
                    "i" | "em" | "var" => l.italic = true,
                    "u" => l.underline = true,
                    "code" | "tt" | "kbd" => l.mono = true,
                    "pre" => (l.mono, l.pre) = (true, true),
                    "h1" => (l.size, l.bold) = (l.size * 1.5, true),
                    "h2" => (l.size, l.bold) = (l.size * 1.3, true),
                    "h3" => (l.size, l.bold) = (l.size * 1.15, true),
                    "h4" | "h5" | "h6" => l.bold = true,
                    "ul" | "ol" | "blockquote" => l.indent += 14.0,
                    "a" => {
                        l.href = Some(remex_config::xml::unescape(get("href")));
                        l.underline = true;
                        l.color = Color::eval("var(--bluish)", scheme.vars()).unwrap_or(l.color);
                    }
                    _ => {}
                }
                for r in rules.iter().filter(|r| r.matches(name, get("class"), get("id"))) {
                    apply(&mut l, &r.props, scheme);
                }
                apply(&mut l, &declarations(get("style")), scheme);
                if matches!(name, "body" | "html") {
                    doc.background = l.background.take().or(doc.background);
                }
                if BLOCKS.contains(&name) {
                    if x > 0.0 && tallest > 0.0 {
                        break_line(&mut x, &mut y, &mut tallest, l.indent, 0.0);
                    }
                    if matches!(name, "p" | "h1" | "h2" | "h3" | "pre") && y > 0.0 {
                        y += l.size * 0.5;
                    }
                    x = l.indent;
                    space = false;
                    if name == "li" {
                        let font = font_of(p, &l, mono);
                        let bullet = Look { underline: false, href: None, ..l.clone() };
                        doc.pieces.push(Piece {
                            x: x - 11.0,
                            y,
                            w: 6.0,
                            text: "•".into(),
                            font,
                            look: bullet,
                        });
                    }
                }
                if !alone && !matches!(name, "img" | "hr" | "meta" | "link") {
                    stack.push((name.to_owned(), l));
                }
            }
            Token::Close(name) => {
                if let Some(i) = stack.iter().rposition(|s| s.0 == name).filter(|i| *i > 0) {
                    stack.truncate(i);
                }
                if BLOCKS.contains(&name) && tallest > 0.0 {
                    let indent = stack.last().expect("never empty").1.indent;
                    break_line(&mut x, &mut y, &mut tallest, indent, 0.0);
                    space = false;
                }
            }
            Token::Text(_) if look.hidden => {}
            Token::Text(text) => {
                let text = remex_config::xml::unescape(text);
                let font = font_of(p, &look, mono);
                let line = look.size * 1.4;
                if look.pre {
                    for (i, part) in text.split('\n').enumerate() {
                        if i > 0 {
                            break_line(&mut x, &mut y, &mut tallest, look.indent, line);
                        }
                        let part = part.replace('\t', "    ");
                        let w = p.text_width(font, &part);
                        doc.pieces.push(Piece { x, y, w, text: part, font, look: look.clone() });
                        x += w;
                        tallest = line;
                        doc.width = doc.width.max(x);
                    }
                    continue;
                }
                let mut run = String::new();
                let mut start = x;
                for word in text.split_inclusive(char::is_whitespace) {
                    let bare = word.trim_end();
                    if !bare.is_empty() {
                        let w = p.text_width(font, bare);
                        let gap = if space && x > look.indent { p.backend.advance(font, " ") } else { 0.0 };
                        if x + gap + w > width && x > look.indent {
                            flush(&mut doc, &mut run, start, x, y, font, &look);
                            break_line(&mut x, &mut y, &mut tallest, look.indent, line);
                            start = x;
                        } else if gap > 0.0 {
                            run.push(' ');
                            x += gap;
                        }
                        run.push_str(bare);
                        x += w;
                        tallest = tallest.max(line);
                        space = false;
                        doc.width = doc.width.max(x.min(width));
                    }
                    space |= bare.len() < word.len();
                }
                flush(&mut doc, &mut run, start, x, y, font, &look);
            }
        }
    }
    doc.height = y + tallest;
    doc
}

fn flush(doc: &mut Doc, run: &mut String, x: f32, end: f32, y: f32, font: FontId, look: &Look) {
    if !run.is_empty() {
        doc.pieces.push(Piece { x, y, w: end - x, text: std::mem::take(run), font, look: look.clone() });
    }
}

fn font_of(p: &Painter, l: &Look, mono: &str) -> FontId {
    let family = if l.mono { mono.to_owned() } else { String::new() };
    p.backend.font(&FontSpec { family, size: l.size, bold: l.bold, italic: l.italic })
}

/// Draws a document and returns where its links are.
pub fn draw(p: &mut Painter, doc: &Doc, x: f32, y: f32) -> Vec<(Rect, String)> {
    let mut links = Vec::new();
    for d in &doc.pieces {
        let r = Rect::new(x + d.x, y + d.y, d.w, d.look.size * 1.4);
        if let Some(b) = d.look.background {
            p.rounded(r, b, 2.0);
        }
        let baseline = p.baseline(d.font, r);
        let mut at = r.x;
        for c in clusters(&d.text) {
            p.glyph(d.font, c, at, baseline, d.look.color);
            at += p.backend.advance(d.font, c);
        }
        if d.look.underline {
            p.rect(Rect::new(r.x, baseline + 2.0, d.w, 1.0), d.look.color.fade(0.6));
        }
        if let Some(h) = &d.look.href {
            links.push((r, h.clone()));
        }
    }
    links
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
        let css = parse_css("p, div.a { color: red; } #b {}");
        assert!(
            css[1].matches("div", "x a", "") && !css[1].matches("p", "a", "") && css[2].matches("i", "", "b")
        );
    }
}
