//! The small part of HTML and CSS that plugins use in popups and phantoms.

use crate::paint::{Painter, clusters};
use crate::scene::{FontId, FontSpec, Rect};
use remex_theme::{Color, ColorScheme, Vars};
use std::rc::Rc;

/// What the text around a document looks like.
#[derive(Clone, PartialEq)]
pub struct Base {
    /// The font of code.
    pub mono: String,
    pub size: f32,
    /// Is all text in the font of code?
    pub code: bool,
    /// Height of a line, or that of the font.
    pub line: Option<f32>,
    /// Keep the margins at the top and bottom.
    pub margins: bool,
    /// Where lines wrap.
    pub width: f32,
}

/// Properties that elements inherit.
#[derive(Clone, Debug)]
struct Look {
    color: Color,
    size: f32,
    line: Option<f32>,
    bold: bool,
    italic: bool,
    underline: bool,
    family: Family,
    href: Option<Rc<str>>,
    pre: bool,
    hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Family {
    Code,
    System,
}

/// Properties of a single element. Sides are top, right, bottom, left.
#[derive(Clone, Debug, Default)]
struct Sides {
    margin: [f32; 4],
    padding: [f32; 4],
    border: [f32; 4],
    border_color: Option<Color>,
    background: Option<Color>,
    radius: f32,
    block: bool,
}

impl Sides {
    /// Space between the outer edge and the content on a side.
    fn inner(&self, side: usize) -> f32 {
        self.border[side] + self.padding[side]
    }

    fn is_visible(&self) -> bool {
        self.background.is_some() || (self.border_color.is_some() && self.border != [0.0; 4])
    }
}

/// A background or border. Blocks end where the document does, so their width
/// is only known in the end.
struct Shape {
    r: Rect,
    /// Space to the right edge of the document.
    right: Option<f32>,
    sides: Sides,
}

struct Piece {
    x: f32,
    w: f32,
    /// Top of its line, and height of that.
    y: f32,
    h: f32,
    baseline: f32,
    text: String,
    font: FontId,
    size: f32,
    color: Color,
    underline: bool,
    href: Option<Rc<str>>,
}

struct Picture {
    r: Rect,
    source: Rc<str>,
    href: Option<Rc<str>>,
}

#[derive(Default)]
pub struct Doc {
    pub width: f32,
    pub height: f32,
    pub background: Option<Color>,
    shapes: Vec<Shape>,
    pieces: Vec<Piece>,
    pictures: Vec<Picture>,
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

/// A tag with classes and an id, as part of a selector or an element.
#[derive(Debug, Default, PartialEq)]
struct Name {
    tag: String,
    classes: Vec<String>,
    id: String,
}

impl Name {
    fn parse(s: &str) -> Name {
        let mut out = Name::default();
        let mut rest = s.trim_start_matches('*');
        while !rest.is_empty() {
            let end = rest[1..].find(['.', '#', ':']).map_or(rest.len(), |i| i + 1);
            match rest.as_bytes()[0] {
                b'.' => out.classes.push(rest[1..end].to_owned()),
                b'#' => out.id = rest[1..end].to_owned(),
                b':' if &rest[..end] == ":root" => out.tag = "html".to_owned(),
                b':' => out.tag = "?".to_owned(),
                _ => out.tag = rest[..end].to_owned(),
            }
            rest = &rest[end..];
        }
        out
    }

    fn matches(&self, e: &Name) -> bool {
        (self.tag.is_empty() || self.tag == e.tag)
            && (self.id.is_empty() || self.id == e.id)
            && self.classes.iter().all(|c| e.classes.contains(c))
    }
}

struct Rule {
    /// The element itself comes last, after those it is inside of.
    path: Vec<Name>,
    props: Rc<Vec<(String, String)>>,
}

impl Rule {
    fn weight(&self) -> usize {
        let one = |n: &Name| {
            usize::from(!n.id.is_empty()) * 10_000 + n.classes.len() * 100 + usize::from(!n.tag.is_empty())
        };
        self.path.iter().map(one).sum()
    }

    fn matches(&self, stack: &[Element], e: &Name) -> bool {
        let Some((last, outer)) = self.path.split_last() else { return false };
        let mut around = stack.iter().rev();
        last.matches(e) && outer.iter().rev().all(|n| around.any(|e| n.matches(&e.name)))
    }
}

fn declarations(s: &str) -> Vec<(String, String)> {
    s.split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().trim_end_matches("!important").trim_end().to_owned()))
        .collect()
}

fn parse_css(s: &str) -> Vec<Rule> {
    let mut plain = String::new();
    let mut rest = s;
    while let Some((before, comment)) = rest.split_once("/*") {
        plain.push_str(before);
        rest = comment.split_once("*/").map_or("", |c| c.1);
    }
    plain.push_str(rest);
    let mut out = Vec::new();
    for block in plain.split('}') {
        let Some((selectors, body)) = block.split_once('{') else { continue };
        let props = Rc::new(declarations(body));
        for sel in selectors.split(',') {
            let path = sel.split([' ', '\n', '\t', '\r', '>']).filter(|p| !p.is_empty()).map(Name::parse);
            out.push(Rule { path: path.collect(), props: props.clone() });
        }
    }
    out.sort_by_key(Rule::weight);
    out
}

/// A length in points; `size` is that of the font and `root` of the text.
fn length(v: &str, size: f32, root: f32) -> Option<f32> {
    let v = v.trim();
    let n = |s: &str| s.trim().parse::<f32>().ok();
    if let Some(x) = v.strip_suffix("rem") {
        return Some(n(x)? * root);
    }
    if let Some(x) = v.strip_suffix("em") {
        return Some(n(x)? * size);
    }
    if let Some(x) = v.strip_suffix('%') {
        return Some(n(x)? / 100.0 * size);
    }
    n(v.trim_end_matches("px").trim_end_matches("pt"))
}

/// Between one and four lengths, as in `margin: 1px 2px`.
fn four(v: &str, size: f32, root: f32) -> Option<[f32; 4]> {
    let l: Vec<f32> = v.split_ascii_whitespace().map(|v| length(v, size, root).unwrap_or(0.0)).collect();
    let at = |i: usize, other: usize| l.get(i).or(l.get(other)).or(l.first()).copied();
    Some([at(0, 0)?, at(1, 0)?, at(2, 0)?, at(3, 1)?])
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

fn apply(l: &mut Look, s: &mut Sides, props: &[(String, String)], vars: &Vars, root: f32) {
    for (k, v) in props {
        let color = |v: &str| Color::eval(v, vars);
        match k.as_str() {
            "color" => l.color = color(v).unwrap_or(l.color),
            "background-color" | "background" => s.background = color(v).or(s.background),
            "font-size" => l.size = length(v, l.size, root).unwrap_or(l.size),
            "font-weight" => l.bold = v == "bold" || v.parse().is_ok_and(|n: i32| n >= 600),
            "font-style" => l.italic = v == "italic",
            "font-family" => {
                let code = v.contains("mono") || (l.family == Family::Code && !v.contains("system"));
                l.family = if code { Family::Code } else { Family::System };
            }
            "line-height" => {
                let plain = v.parse::<f32>().ok().map(|n| n * l.size);
                l.line = plain.or_else(|| length(v, l.size, root)).or(l.line);
            }
            "text-decoration" => l.underline = v.contains("underline"),
            "display" => {
                l.hidden |= v == "none";
                s.block = v == "block" || (s.block && v != "inline" && v != "inline-block");
            }
            "border-radius" => s.radius = four(v, l.size, root).map_or(0.0, |r| r[0]),
            "border-color" => s.border_color = color(v),
            "border-width" => s.border = four(v, l.size, root).unwrap_or_default(),
            "margin" => s.margin = four(v, l.size, root).unwrap_or_default(),
            "padding" => s.padding = four(v, l.size, root).unwrap_or_default(),
            _ => {
                let Some((what, side)) = k.split_once('-').or((k == "border").then_some(("border", "")))
                else {
                    continue;
                };
                let side = SIDES.iter().position(|s| *s == side);
                match (what, side) {
                    ("margin", Some(i)) => s.margin[i] = length(v, l.size, root).unwrap_or(0.0),
                    ("padding", Some(i)) => s.padding[i] = length(v, l.size, root).unwrap_or(0.0),
                    // Like `1px solid red`.
                    ("border", side) if side.is_some() || k == "border" => {
                        let mut parts = v.splitn(3, char::is_whitespace);
                        let width = parts.next().and_then(|w| length(w, l.size, root)).unwrap_or(0.0);
                        s.border_color = parts.nth(1).and_then(color).or(s.border_color).or(Some(l.color));
                        match side {
                            Some(i) => s.border[i] = width,
                            None => s.border = [width; 4],
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

const BLOCKS: &[&str] = &[
    "div",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "pre",
    "body",
    "html",
    "blockquote",
    "hr",
];

/// Tags that have no end.
const ALONE: &[&str] = &["br", "img", "hr", "meta", "link"];

struct Element {
    name: Name,
    look: Look,
    sides: Sides,
    /// Edges of the content.
    left: f32,
    right: f32,
    /// What it is drawn with, and where it began.
    shape: Option<usize>,
    at: (f32, f32),
    line: usize,
}

struct Builder<'a, 'b> {
    p: &'a Painter<'b>,
    base: &'a Base,
    doc: Doc,
    x: f32,
    y: f32,
    /// A margin that may still become part of a larger one.
    margin: f32,
    /// Height of the line so far, and its number.
    tallest: f32,
    line: usize,
    /// First piece and picture of the line.
    from: (usize, usize),
    /// Shapes that end in the line, with their fonts.
    inline: Vec<(usize, FontId)>,
    /// Is a space due before the next word?
    space: bool,
}

impl Builder<'_, '_> {
    fn font(&self, l: &Look) -> FontId {
        let family = if l.family == Family::Code { self.base.mono.clone() } else { String::new() };
        self.p.backend.font(&FontSpec { family, size: l.size, bold: l.bold, italic: l.italic })
    }

    fn line_height(&self, l: &Look) -> f32 {
        // Larger text needs higher lines.
        l.line.or(self.base.line.map(|h| h * l.size / self.base.size)).unwrap_or(l.size * 1.4)
    }

    /// Something is about to be placed, so the margin before it is final.
    fn settle(&mut self) {
        if self.y > 0.0 || self.base.margins {
            self.y += self.margin;
        }
        self.margin = 0.0;
    }

    /// Ends the line and lines up what is on it.
    fn finish(&mut self, left: f32) {
        let h = self.tallest;
        let pieces = &mut self.doc.pieces[self.from.0..];
        let middle = |font: FontId, y: f32| {
            let m = self.p.backend.metrics(font);
            y + (h + m.ascent - m.descent) / 2.0
        };
        let largest = pieces.iter().max_by(|a, b| a.size.total_cmp(&b.size)).map(|p| p.font);
        let baseline = |own: FontId| middle(largest.unwrap_or(own), self.y);
        for p in pieces.iter_mut() {
            (p.y, p.h, p.baseline) = (self.y, h, baseline(p.font));
        }
        for i in &mut self.doc.pictures[self.from.1..] {
            i.r.y = self.y + (h - i.r.h) / 2.0;
        }
        for (i, font) in self.inline.drain(..) {
            let (s, m) = (&mut self.doc.shapes[i], self.p.backend.metrics(font));
            let (top, bottom) = (s.sides.inner(0), s.sides.inner(2));
            // Without any text the line decides about the height.
            let (up, down) = match largest {
                Some(_) => (baseline(font) - m.ascent, baseline(font) + m.descent),
                None => (self.y, self.y + h),
            };
            (s.r.y, s.r.h) = (up - top, down - up + top + bottom);
        }
        self.from = (self.doc.pieces.len(), self.doc.pictures.len());
        self.y += h;
        (self.x, self.tallest, self.space) = (left, 0.0, false);
        self.line += 1;
    }

    fn finish_if_begun(&mut self, left: f32) {
        if self.tallest > 0.0 {
            self.finish(left);
        }
        (self.x, self.space) = (left, false);
    }

    fn widen(&mut self, right: f32) {
        self.doc.width = self.doc.width.max(right);
    }

    /// Space to the right of the content of an element.
    fn inset(&self, e: &Element) -> f32 {
        self.base.width - e.right
    }

    fn open(&mut self, name: Name, look: Look, sides: Sides, parent: Option<&Element>) -> Element {
        let (left, right) = parent.map_or((0.0, self.base.width), |p| (p.left, p.right));
        let mut shape = None;
        let mut e = Element { name, look, left, right, shape, at: (0.0, 0.0), line: 0, sides };
        let s = &e.sides;
        if s.block {
            self.finish_if_begun(left);
            self.margin = self.margin.max(s.margin[0]);
            let visible = s.is_visible();
            if visible || s.inner(0) > 0.0 {
                self.settle();
            }
            if visible {
                shape = Some(self.doc.shapes.len());
                let r = Rect::new(left + s.margin[3], self.y, 0.0, 0.0);
                let inset = self.base.width - right + s.margin[1];
                self.doc.shapes.push(Shape { r, right: Some(inset), sides: s.clone() });
            }
            self.y += s.inner(0);
            e.left += s.margin[3] + s.inner(3);
            e.right = (e.right - s.margin[1] - s.inner(1)).max(e.left + 20.0);
            self.x = e.left;
        } else if s.margin[3] + s.inner(3) > 0.0 || s.is_visible() {
            if std::mem::take(&mut self.space) && self.x > left {
                self.x += self.p.backend.advance(self.font(&e.look), " ");
            }
            self.x += s.margin[3];
            if s.is_visible() {
                shape = Some(self.doc.shapes.len());
                self.doc.shapes.push(Shape { r: Rect::default(), right: None, sides: s.clone() });
            }
            (e.at, e.line) = ((self.x, 0.0), self.line);
            self.x += s.inner(3);
        }
        e.shape = shape;
        e
    }

    fn close(&mut self, e: Element, parent_left: f32) {
        let s = &e.sides;
        if s.block {
            self.finish_if_begun(parent_left);
            if s.inner(2) > 0.0 || e.shape.is_some() {
                self.settle();
                self.y += s.inner(2);
            }
            self.margin = self.margin.max(s.margin[2]);
            if let Some(i) = e.shape {
                let top = self.doc.shapes[i].r.y;
                self.doc.shapes[i].r.h = self.y - top;
                self.widen(e.left + s.inner(1) + s.margin[1]);
            }
            return;
        }
        self.x += s.inner(1);
        if let Some(i) = e.shape {
            // Wrapped ones only have a background in the line they end in.
            let from = if e.line == self.line { e.at.0 } else { e.left };
            self.doc.shapes[i].r = Rect::new(from, self.y, self.x - from, 0.0);
            self.inline.push((i, self.font(&e.look)));
            self.settle_line(&e.look);
        }
        self.x += s.margin[1];
        self.widen(self.x + self.inset(&e));
    }

    /// Makes the line at least as high as its text.
    fn settle_line(&mut self, l: &Look) {
        if self.tallest == 0.0 {
            self.settle();
        }
        self.tallest = self.tallest.max(self.line_height(l));
    }

    fn put(&mut self, e: &Element, x: f32, w: f32, text: String) {
        let l = &e.look;
        self.settle_line(l);
        self.doc.pieces.push(Piece {
            x,
            w,
            y: 0.0,
            h: 0.0,
            baseline: 0.0,
            text,
            font: self.font(l),
            size: l.size,
            color: l.color,
            underline: l.underline,
            href: l.href.clone(),
        });
    }

    fn text(&mut self, e: &Element, text: &str) {
        let font = self.font(&e.look);
        if e.look.pre {
            for (i, part) in text.split('\n').enumerate() {
                if i > 0 {
                    self.settle_line(&e.look);
                    self.finish(e.left);
                }
                if !part.is_empty() {
                    let part = part.trim_end_matches('\r').replace('\t', "    ");
                    let w = self.p.text_width(font, &part);
                    self.put(e, self.x, w, part);
                    self.x += w;
                    self.widen(self.x + self.inset(e));
                }
            }
            return;
        }
        let mut run = String::new();
        let mut start = self.x;
        let blank = |c: char| c.is_ascii_whitespace();
        for word in text.split_inclusive(blank) {
            let bare = word.trim_end_matches(blank);
            if !bare.is_empty() {
                let w = self.p.text_width(font, bare);
                let gap = match self.space && self.x > e.left {
                    true => self.p.backend.advance(font, " "),
                    false => 0.0,
                };
                if self.x + gap + w > e.right && self.x > e.left {
                    if !run.is_empty() {
                        self.put(e, start, self.x - start, std::mem::take(&mut run));
                    }
                    self.finish(e.left);
                    start = self.x;
                } else if gap > 0.0 {
                    // A space in front belongs to the text before, not to a link.
                    match run.is_empty() {
                        true => start += gap,
                        false => run.push(' '),
                    }
                    self.x += gap;
                }
                run.push_str(bare);
                self.x += w;
                self.space = false;
                self.settle_line(&e.look);
                self.widen(self.x + self.inset(e));
            }
            self.space |= bare.len() < word.len();
        }
        if !run.is_empty() {
            self.put(e, start, self.x - start, run);
        }
    }

    fn picture(&mut self, e: &Element, source: &str, width: &str, height: &str) {
        let natural = picture_size(self.p, source);
        let root = self.base.size;
        let given = |v: &str| length(v, e.look.size, root).filter(|n| *n > 0.0);
        let (w, h) = match (given(width), given(height), natural) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some(n)) => (w, w * n.1 / n.0.max(1.0)),
            (None, Some(h), Some(n)) => (h * n.0 / n.1.max(1.0), h),
            (_, _, Some(n)) => n,
            _ => return,
        };
        if std::mem::take(&mut self.space) && self.x > e.left {
            self.x += self.p.backend.advance(self.font(&e.look), " ");
        }
        if self.x + w > e.right && self.x > e.left {
            self.finish(e.left);
        }
        if self.tallest == 0.0 {
            self.settle();
        }
        self.tallest = self.tallest.max(h);
        let r = Rect::new(self.x, self.y, w, h);
        self.doc.pictures.push(Picture { r, source: source.into(), href: e.look.href.clone() });
        self.x += w;
        self.widen(self.x + self.inset(e));
    }
}

/// How elements look without any style.
fn defaults(l: &mut Look, s: &mut Sides, name: &str, root: f32) {
    let em = |n: f32| n * root;
    match name {
        "b" | "strong" => l.bold = true,
        "i" | "em" | "var" => l.italic = true,
        "u" => l.underline = true,
        "code" | "tt" | "kbd" => l.family = Family::Code,
        "pre" => (l.family, l.pre) = (Family::Code, true),
        "h1" => (l.size, l.bold) = (l.size * 1.5, true),
        "h2" => (l.size, l.bold) = (l.size * 1.3, true),
        "h3" => (l.size, l.bold) = (l.size * 1.15, true),
        "h4" | "h5" | "h6" => l.bold = true,
        "small" => l.size *= 0.85,
        "big" => l.size *= 1.2,
        _ => {}
    }
    match name {
        "p" | "pre" => (s.margin[0], s.margin[2]) = (em(1.0), em(1.0)),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => (s.margin[0], s.margin[2]) = (em(0.8), em(0.8)),
        "ul" | "ol" => (s.margin[0], s.margin[2], s.padding[3]) = (em(1.0), em(1.0), em(2.5)),
        "blockquote" => s.margin = [em(1.0), em(2.0), em(1.0), em(2.0)],
        _ => {}
    }
    s.block = BLOCKS.contains(&name);
}

pub fn layout(p: &Painter, source: &str, scheme: &ColorScheme, base: &Base) -> Doc {
    let tokens = tokens(source);
    // Styles count for everything, wherever they are.
    let mut css = String::new();
    for w in tokens.windows(2) {
        if let [Token::Open("style", ..), Token::Text(text)] = w {
            css.push_str(text);
        }
    }
    let rules = parse_css(&css);
    let mut vars = scheme.vars();
    let own = || rules.iter().flat_map(|r| r.props.iter()).filter(|(k, _)| k.starts_with("--"));
    let mut more;
    if own().next().is_some() {
        more = vars.clone();
        more.extend(own().cloned());
        vars = &more;
    }
    let family = if base.code { Family::Code } else { Family::System };
    let plain = Look {
        color: scheme.foreground(),
        size: base.size,
        line: None,
        bold: false,
        italic: false,
        underline: false,
        family,
        href: None,
        pre: false,
        hidden: false,
    };
    let mut b = Builder {
        p,
        base,
        doc: Doc::default(),
        x: 0.0,
        y: 0.0,
        margin: 0.0,
        tallest: 0.0,
        line: 0,
        from: (0, 0),
        inline: vec![],
        space: false,
    };
    let mut stack: Vec<Element> = Vec::new();
    let mode = if scheme.is_dark() { "dark" } else { "light" };
    let explicit = tokens.iter().find_map(|t| match t {
        Token::Open("html", attrs, _) => Some(attrs.clone()),
        _ => None,
    });
    let root = Token::Open("html", explicit.unwrap_or_default(), false);
    let mut in_style = false;
    for t in std::iter::once(&root).chain(&tokens) {
        match t {
            Token::Open("style", ..) => in_style = true,
            Token::Close("style") => in_style = false,
            Token::Text(_) if in_style => {}
            Token::Open("br", ..) => {
                let e = stack.last().expect("has the root");
                b.settle_line(&e.look);
                b.finish(e.left);
            }
            Token::Open("html", ..) if !stack.is_empty() => {}
            Token::Open(tag, attrs, alone) => {
                let get = |k: &str| attrs.iter().find(|a| a.0 == k).map_or("", |a| a.1);
                let mut name = Name {
                    tag: (*tag).to_owned(),
                    classes: get("class").split_ascii_whitespace().map(str::to_owned).collect(),
                    id: get("id").to_owned(),
                };
                if *tag == "html" {
                    name.classes.push(mode.to_owned());
                }
                let mut l = stack.last().map_or_else(|| plain.clone(), |e| e.look.clone());
                let mut s = Sides::default();
                defaults(&mut l, &mut s, tag, base.size);
                if *tag == "a" {
                    l.href = Some(remex_config::xml::unescape(get("href")).into());
                    l.underline = true;
                    l.color = Color::eval("var(--bluish)", vars).unwrap_or(l.color);
                }
                for r in rules.iter().filter(|r| r.matches(&stack, &name)) {
                    apply(&mut l, &mut s, &r.props, vars, base.size);
                }
                apply(&mut l, &mut s, &declarations(get("style")), vars, base.size);
                if matches!(*tag, "body" | "html") {
                    b.doc.background = s.background.take().or(b.doc.background);
                }
                if *tag == "img" {
                    let e = Element {
                        name,
                        look: l,
                        left: stack.last().map_or(0.0, |e| e.left),
                        right: stack.last().map_or(base.width, |e| e.right),
                        shape: None,
                        at: (0.0, 0.0),
                        line: 0,
                        sides: s,
                    };
                    if !e.look.hidden {
                        b.picture(&e, get("src"), get("width"), get("height"));
                    }
                    continue;
                }
                if l.hidden {
                    s = Sides::default();
                }
                let item = *tag == "li" && !l.hidden;
                let e = b.open(name, l, s, stack.last());
                if item {
                    let dot = p.text_width(b.font(&e.look), "•");
                    let mut bullet = Element { look: e.look.clone(), name: Name::default(), ..e };
                    bullet.look.underline = false;
                    b.put(&bullet, bullet.left - dot - 6.0, dot, "•".into());
                    stack.push(Element { name: Name::parse("li"), ..bullet });
                } else {
                    stack.push(e);
                }
                if *alone || ALONE.contains(tag) {
                    let e = stack.pop().expect("just added");
                    b.close(e, stack.last().map_or(0.0, |e| e.left));
                }
            }
            Token::Close(tag) => {
                // The root stays until the end.
                if let Some(i) = stack.iter().rposition(|e| e.name.tag == *tag).filter(|i| *i > 0) {
                    while stack.len() > i {
                        let e = stack.pop().expect("is long enough");
                        b.close(e, stack.last().map_or(0.0, |e| e.left));
                    }
                }
            }
            Token::Text(text) => {
                let e = stack.last().expect("has the root");
                if !e.look.hidden {
                    b.text(e, &remex_config::xml::unescape(text));
                }
            }
        }
    }
    while let Some(e) = stack.pop() {
        b.close(e, stack.last().map_or(0.0, |e| e.left));
    }
    if base.margins {
        b.settle();
    }
    let mut doc = b.doc;
    doc.height = b.y;
    for s in &mut doc.shapes {
        if let Some(right) = s.right {
            s.r.w = (doc.width - right - s.r.x).max(0.0);
        }
    }
    doc
}

/// The natural size of a picture: a file of a package or `data:` in base64.
fn picture_size(p: &Painter, source: &str) -> Option<(f32, f32)> {
    match source.strip_prefix("data:") {
        Some(_) => p.picture_size(source, &mut || decode_data(source)),
        None => p.texture_size(resource(source)),
    }
}

fn resource(source: &str) -> &str {
    source.strip_prefix("res://").unwrap_or(source)
}

fn decode_data(source: &str) -> Option<remex_theme::Image> {
    remex_theme::decode_png(&base64(source.split_once("base64,")?.1))
}

fn base64(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut bits, mut have) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = bits << 6 | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

/// Draws a document and returns where its links are.
pub fn draw(p: &mut Painter, doc: &Doc, x: f32, y: f32) -> Vec<(Rect, Rc<str>)> {
    let mut links = Vec::new();
    for s in &doc.shapes {
        let r = Rect::new(x + s.r.x, y + s.r.y, s.r.w, s.r.h);
        if let Some(c) = s.sides.background {
            p.rounded(r, c, s.sides.radius);
        }
        let [t, right, b, l] = s.sides.border;
        let Some(c) = s.sides.border_color else { continue };
        if t > 0.0 && [right, b, l] == [t; 3] {
            p.outline(r, c, s.sides.radius, t);
            continue;
        }
        for (side, w) in [
            (Rect::new(r.x, r.y, r.w, t), t),
            (Rect::new(r.right() - right, r.y, right, r.h), right),
            (Rect::new(r.x, r.bottom() - b, r.w, b), b),
            (Rect::new(r.x, r.y, l, r.h), l),
        ] {
            if w > 0.0 {
                p.rect(side, c);
            }
        }
    }
    for i in &doc.pictures {
        let r = Rect::new(x + i.r.x, y + i.r.y, i.r.w, i.r.h);
        match i.source.starts_with("data:") {
            true => p.picture(&i.source, &mut || decode_data(&i.source), r),
            false => p.stretched(resource(&i.source), r),
        }
        links.extend(i.href.clone().map(|h| (r, h)));
    }
    for d in &doc.pieces {
        let (r, baseline) = (Rect::new(x + d.x, y + d.y, d.w, d.h), y + d.baseline);
        let mut at = r.x;
        for c in clusters(&d.text) {
            p.glyph(d.font, c, at, baseline, d.color);
            at += p.backend.advance(d.font, c);
        }
        if d.underline {
            p.rect(Rect::new(r.x, baseline + 2.0, d.w, 1.0), d.color.fade(0.6));
        }
        links.extend(d.href.clone().map(|h| (r, h)));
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
    }

    #[test]
    fn matches_selectors() {
        let css =
            parse_css("/* a { } */ html.dark .a > b.x { color: red } b { color: blue; } #i, i:hover {}");
        // Sorted by how exact they are.
        assert_eq!(css.iter().map(Rule::weight).collect::<Vec<_>>(), [1, 1, 302, 10_000]);
        let plain = Look {
            color: Color::BLACK,
            size: 1.0,
            line: None,
            bold: false,
            italic: false,
            underline: false,
            family: Family::Code,
            href: None,
            pre: false,
            hidden: false,
        };
        let e = |name: &str| Element {
            name: Name::parse(name),
            look: plain.clone(),
            sides: Sides::default(),
            left: 0.0,
            right: 0.0,
            shape: None,
            at: (0.0, 0.0),
            line: 0,
        };
        let r = &css[2];
        let name = Name::parse("b.x.y");
        assert!(r.matches(&[e("html.dark"), e("div.a"), e("p")], &name));
        assert!(!r.matches(&[e("html.light"), e("div.a")], &name));
        assert!(!r.matches(&[e("html.dark"), e("div.a")], &Name::parse("b")));
        assert_eq!(four("1px 2em", 10.0, 12.0), Some([1.0, 20.0, 1.0, 20.0]));
        assert_eq!(four("1 2rem 3 4", 10.0, 12.0), Some([1.0, 24.0, 3.0, 4.0]));
        assert_eq!(base64("aGVsbG8="), b"hello");
    }
}
