//! Selectors, rules and properties.

use remex_theme::{Color, Vars};
use std::rc::Rc;

/// Properties that elements inherit.
#[derive(Clone, Debug)]
pub struct Look {
    pub color: Color,
    pub size: f32,
    /// The size around the element, which its own is a part of.
    pub around: f32,
    pub line: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub family: Family,
    pub link: Option<Rc<Link>>,
    pub space: Space,
    pub align: Align,
    /// In front of the items of a list; `1` stands for their numbers.
    pub marker: Option<char>,
    pub hidden: bool,
}

/// Where a link leads to, and what it tells about that.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub href: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Family {
    Code,
    System,
}

/// What happens to blanks and long lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Space {
    Normal,
    NoWrap,
    Pre,
    PreWrap,
}

/// Part of the free space that goes to the left of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Align(pub f32);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Display {
    #[default]
    Inline,
    /// A box of its own within a line.
    Boxed,
    Block,
}

/// Properties of a single element. Sides are top, right, bottom, left, and
/// corners begin at the top left.
#[derive(Clone, Debug, Default)]
pub struct Sides {
    pub display: Display,
    pub margin: [f32; 4],
    pub padding: [f32; 4],
    /// Widths of the borders. They take space even without a style.
    pub border: [f32; 4],
    pub solid: [bool; 4],
    pub colors: [Option<Color>; 4],
    pub background: Option<Color>,
    pub radius: [f32; 4],
    /// Width and height of a picture.
    pub size: [Option<f32>; 2],
    /// Is a picture made smaller if there is no room for it?
    pub fit: bool,
    relative: bool,
    place: [Option<f32>; 4],
}

impl Sides {
    /// Space between the outer edge and the content on a side.
    pub fn inner(&self, side: usize) -> f32 {
        self.border[side] + self.padding[side]
    }

    pub fn has_border(&self, side: usize) -> bool {
        self.solid[side] && self.border[side] > 0.0
    }

    pub fn is_visible(&self) -> bool {
        self.background.is_some_and(|c| c.a > 0.0) || (0..4).any(|i| self.has_border(i))
    }

    /// How far it is moved from its place, which stays empty.
    pub fn shift(&self) -> (f32, f32) {
        let [top, right, bottom, left] = self.place;
        let one = |a: Option<f32>, b: Option<f32>| a.or(b.map(|b| -b)).unwrap_or(0.0);
        if self.relative { (one(left, right), one(top, bottom)) } else { (0.0, 0.0) }
    }
}

/// A tag with classes and an id, as part of a selector or an element.
#[derive(Debug, Default, PartialEq)]
pub struct Name {
    pub tag: String,
    pub classes: Vec<String>,
    pub id: String,
}

impl Name {
    pub fn parse(s: &str) -> Name {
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

pub struct Rule {
    /// The element itself comes last, after those it is inside of.
    path: Vec<Name>,
    pub props: Rc<Vec<(String, String)>>,
}

impl Rule {
    fn weight(&self) -> usize {
        let one = |n: &Name| {
            usize::from(!n.id.is_empty()) * 10_000 + n.classes.len() * 100 + usize::from(!n.tag.is_empty())
        };
        self.path.iter().map(one).sum()
    }

    /// `around` has the elements that it is inside of.
    pub fn matches<'a>(&self, around: impl DoubleEndedIterator<Item = &'a Name>, e: &Name) -> bool {
        let Some((last, outer)) = self.path.split_last() else { return false };
        let mut around = around.rev();
        last.matches(e) && outer.iter().rev().all(|n| around.any(|e| n.matches(e)))
    }
}

pub fn declarations(s: &str) -> Vec<(String, String)> {
    s.split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().trim_end_matches("!important").trim_end().to_owned()))
        .collect()
}

pub fn parse(s: &str) -> Vec<Rule> {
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
pub fn length(v: &str, size: f32, root: f32) -> Option<f32> {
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

/// Splits at blanks that are not in parentheses.
fn words(v: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0;
    let blank = move |c: char| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth <= 0 && c.is_whitespace()
    };
    v.split(blank).filter(|w| !w.is_empty())
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
const CORNERS: [&str; 4] = ["top-left", "top-right", "bottom-right", "bottom-left"];

pub fn apply(l: &mut Look, s: &mut Sides, props: &[(String, String)], vars: &Vars, root: f32) {
    for (k, v) in props {
        let color = |v: &str| Color::eval(v, vars);
        let side = |name: &str| SIDES.iter().position(|s| *s == name);
        match k.as_str() {
            "color" => l.color = color(v).unwrap_or(l.color),
            "background-color" | "background" => s.background = color(v).or(s.background),
            "font-size" => l.size = length(v, l.around, root).unwrap_or(l.size),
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
            "text-decoration" => {
                (l.underline, l.strike) = (v.contains("underline"), v.contains("line-through"));
            }
            "text-align" => {
                l.align = Align(match v.as_str() {
                    "center" => 0.5,
                    "right" | "end" => 1.0,
                    _ => 0.0,
                });
            }
            "white-space" => {
                l.space = match v.as_str() {
                    "nowrap" => Space::NoWrap,
                    "pre" => Space::Pre,
                    "pre-wrap" => Space::PreWrap,
                    _ => Space::Normal,
                };
            }
            "list-style-type" | "list-style" => {
                l.marker = match v.as_str() {
                    "none" => None,
                    "circle" => Some('◦'),
                    "square" => Some('▪'),
                    "decimal" => Some('1'),
                    v if v.starts_with(['"', '\'']) => v[1..].chars().next(),
                    _ => Some('•'),
                };
            }
            "display" => {
                l.hidden |= v == "none";
                s.display = match v.as_str() {
                    "inline" => Display::Inline,
                    "inline-block" => Display::Boxed,
                    "block" | "list-item" => Display::Block,
                    _ => s.display,
                };
            }
            "width" if !v.ends_with('%') => s.size[0] = length(v, l.size, root),
            "height" if !v.ends_with('%') => s.size[1] = length(v, l.size, root),
            "max-width" => s.fit = v == "100%",
            "position" => s.relative = v == "relative",
            "margin" => s.margin = four(v, l.size, root).unwrap_or_default(),
            "padding" => s.padding = four(v, l.size, root).unwrap_or_default(),
            "border-radius" => s.radius = four(v, l.size, root).unwrap_or_default(),
            _ => {
                if let Some(i) = side(k) {
                    s.place[i] = length(v, l.size, root);
                    continue;
                }
                let Some((what, rest)) = k.split_once('-').or((k == "border").then_some(("border", "")))
                else {
                    continue;
                };
                let corner = CORNERS.iter().position(|c| rest.strip_suffix("-radius") == Some(*c));
                match (what, side(rest), corner) {
                    ("margin", Some(i), _) => s.margin[i] = length(v, l.size, root).unwrap_or(0.0),
                    ("padding", Some(i), _) => s.padding[i] = length(v, l.size, root).unwrap_or(0.0),
                    ("border", _, Some(i)) => s.radius[i] = length(v, l.size, root).unwrap_or(0.0),
                    ("border", ..) => border(s, rest, v, |v| length(v, l.size, root), color),
                    _ => {}
                }
            }
        }
    }
}

/// `what` is a side, a kind, or both, as in `left-color`; nothing means all.
fn border(
    s: &mut Sides,
    what: &str,
    v: &str,
    length: impl Fn(&str) -> Option<f32>,
    color: impl Fn(&str) -> Option<Color>,
) {
    let first = what.split('-').next().unwrap_or("");
    let sides = match SIDES.iter().position(|s| *s == first) {
        Some(i) => i..i + 1,
        None => 0..4,
    };
    let kind = what.rsplit('-').next().unwrap_or("");
    let given: Vec<&str> = words(v).collect();
    if matches!(kind, "width" | "style" | "color") {
        for i in sides.clone() {
            // One value for each side, as with margins.
            let n = if sides.len() == 1 { 0 } else { i };
            let Some(v) = given.get(n).or(given.get(n % 2)).or(given.first()) else { return };
            match kind {
                "width" => s.border[i] = length(v).unwrap_or(0.0),
                "style" => s.solid[i] = !matches!(*v, "none" | "hidden"),
                _ => s.colors[i] = color(v),
            }
        }
        return;
    }
    // Like `1px solid red`, in any order.
    for i in sides {
        (s.border[i], s.solid[i], s.colors[i]) = (0.0, false, None);
        for v in &given {
            match *v {
                "none" | "hidden" => s.solid[i] = false,
                "solid" | "dashed" | "dotted" | "double" => s.solid[i] = true,
                v => match length(v) {
                    Some(w) => s.border[i] = w,
                    None => s.colors[i] = color(v),
                },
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
    "table",
];

/// How elements look without any style, the same as in browsers.
pub fn defaults(l: &mut Look, s: &mut Sides, name: &str) {
    match name {
        "b" | "strong" => l.bold = true,
        "i" | "em" | "var" => l.italic = true,
        "u" => l.underline = true,
        "del" | "s" | "strike" => l.strike = true,
        "ol" => l.marker = Some('1'),
        "ul" if l.marker == Some('1') => l.marker = Some('•'),
        "th" => (l.bold, l.align) = (true, Align(0.5)),
        "code" | "tt" | "kbd" => l.family = Family::Code,
        "pre" => (l.family, l.space) = (Family::Code, Space::Pre),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let i = usize::from(name.as_bytes()[1] - b'1');
            l.size *= [2.0, 1.5, 1.17, 1.0, 0.83, 0.67][i];
            l.bold = true;
        }
        "small" => l.size *= 0.83,
        "big" => l.size *= 1.17,
        _ => {}
    }
    let around = match name {
        "p" | "pre" | "ul" | "ol" | "blockquote" | "h3" => 1.0,
        "h1" => 0.67,
        "h2" => 0.83,
        "h4" => 1.33,
        "h5" => 1.67,
        "h6" => 2.33,
        "hr" => 0.5,
        _ => 0.0,
    };
    (s.margin[0], s.margin[2]) = (around * l.size, around * l.size);
    match name {
        "ul" | "ol" => s.padding[3] = 40.0,
        "td" | "th" => s.padding = [1.0; 4],
        "blockquote" => (s.margin[1], s.margin[3]) = (40.0, 40.0),
        "hr" => (s.border[0], s.solid[0], s.colors[0]) = (1.0, true, Some(l.color.fade(0.4))),
        _ => {}
    }
    if BLOCKS.contains(&name) {
        s.display = Display::Block;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_selectors() {
        let css = parse("/* a { } */ html.dark .a > b.x { color: red } b { color: blue; } #i, i:hover {}");
        // Sorted by how exact they are.
        assert_eq!(css.iter().map(Rule::weight).collect::<Vec<_>>(), [1, 1, 302, 10_000]);
        let r = &css[2];
        let name = Name::parse("b.x.y");
        let is = |around: &[&str], e: &Name| {
            r.matches(around.iter().map(|n| Name::parse(n)).collect::<Vec<_>>().iter(), e)
        };
        assert!(is(&["html.dark", "div.a", "p"], &name));
        assert!(!is(&["html.light", "div.a"], &name));
        assert!(!is(&["html.dark", "div.a"], &Name::parse("b")));
    }

    #[test]
    fn reads_values() {
        assert_eq!(four("1px 2em", 10.0, 12.0), Some([1.0, 20.0, 1.0, 20.0]));
        assert_eq!(four("1 2rem 3 4", 10.0, 12.0), Some([1.0, 24.0, 3.0, 4.0]));
        let read = |css: &str| {
            let mut s = Sides::default();
            for (k, v) in declarations(css) {
                border(
                    &mut s,
                    k.strip_prefix("border").unwrap().trim_start_matches('-'),
                    &v,
                    |v| length(v, 10.0, 10.0),
                    |v| Color::eval(v, &Vars::default()),
                );
            }
            s
        };
        let s = read("border: 2px solid rgb(255, 0, 0); border-left-color: blue; border-top: none");
        assert_eq!(s.border, [0.0, 2.0, 2.0, 2.0]);
        assert_eq!(s.solid, [false, true, true, true]);
        assert_eq!(s.colors[1], Color::eval("#f00", &Vars::default()));
        assert_eq!(s.colors[3], Color::eval("#00f", &Vars::default()));
        assert_eq!(read("border-width: 1px 2px").border, [1.0, 2.0, 1.0, 2.0]);
        assert!(!read("border-width: 1px").is_visible());
    }
}
