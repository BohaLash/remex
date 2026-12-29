//! The part of HTML and CSS that Sublime Text calls minihtml: plugins use it
//! in popups, in phantoms, and in tabs. Tables, numbers in lists and lines
//! through text are more than it has.

mod css;
mod draw;
mod markup;
mod table;

pub use css::Link;
pub use draw::draw;

use crate::paint::Painter;
use crate::scene::{FontId, FontSpec, Rect};
use css::{Align, Display, Family, Look, Name, Rule, Sides, Space, apply, declarations, defaults, length};
use markup::{Token, tokens};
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
    /// Around the body, unless it has a style for that.
    pub body: [f32; 4],
    /// Where lines wrap.
    pub width: f32,
    /// Is it as wide as that even with less in it?
    pub fill: bool,
}

/// A background or border.
struct Shape {
    r: Rect,
    /// Blocks end where the document does, so their width is only known in the
    /// end. This is the space between.
    right: Option<f32>,
    sides: Sides,
}

struct Piece {
    /// As high as its line.
    r: Rect,
    baseline: f32,
    text: String,
    font: FontId,
    color: Color,
    underline: bool,
    strike: bool,
    link: Option<Rc<Link>>,
}

struct Picture {
    r: Rect,
    source: Rc<str>,
    link: Option<Rc<Link>>,
}

/// A document of its own within a line.
struct Boxed {
    x: f32,
    y: f32,
    doc: Doc,
}

#[derive(Default)]
pub struct Doc {
    pub width: f32,
    pub height: f32,
    pub background: Option<Color>,
    shapes: Vec<Shape>,
    pieces: Vec<Piece>,
    pictures: Vec<Picture>,
    boxes: Vec<Boxed>,
    /// The ids of elements, with their top and bottom.
    pub anchors: Vec<(String, f32, f32)>,
}

/// How many pieces, pictures, boxes and shapes there were at some time.
type Marks = [usize; 4];

impl Doc {
    fn marks(&self) -> Marks {
        [self.pieces.len(), self.pictures.len(), self.boxes.len(), self.shapes.len()]
    }

    /// Moves what was added between two times.
    fn shift(&mut self, from: Marks, to: Marks, (dx, dy): (f32, f32)) {
        let moved = |r: &mut Rect| (r.x, r.y) = (r.x + dx, r.y + dy);
        for d in &mut self.pieces[from[0]..to[0]] {
            moved(&mut d.r);
            d.baseline += dy;
        }
        self.pictures[from[1]..to[1]].iter_mut().for_each(|i| moved(&mut i.r));
        self.boxes[from[2]..to[2]].iter_mut().for_each(|b| (b.x, b.y) = (b.x + dx, b.y + dy));
        self.shapes[from[3]..to[3]].iter_mut().for_each(|s| moved(&mut s.r));
    }
}

/// Tags that have no end.
const ALONE: &[&str] = &["br", "img", "hr", "meta", "link"];

struct Element {
    name: Name,
    look: Look,
    sides: Sides,
    /// Edges of the content.
    left: f32,
    right: f32,
    /// The background of a block.
    shape: Option<usize>,
    /// Does it have one within lines?
    span: bool,
    /// Is it a document of its own?
    boxed: bool,
    from: Marks,
    /// The number of its last item.
    count: i64,
    anchor: Option<usize>,
}

impl Element {
    fn new(name: Name, look: Look, sides: Sides) -> Element {
        let (left, right, from) = (0.0, 0.0, Marks::default());
        let (shape, span, boxed, count, anchor) = (None, false, false, 0, None);
        Element { name, look, sides, left, right, shape, span, boxed, from, count, anchor }
    }
}

/// An element within lines that has a background or border.
struct Span {
    /// Its part in the current line, and where that begins.
    shape: usize,
    x: f32,
    font: FontId,
}

/// A line that is not at the left.
struct Aligned {
    from: Marks,
    to: Marks,
    spans: Vec<usize>,
    /// Where it ends, and the space between the edge of its block and of the
    /// document.
    end: f32,
    inset: f32,
    align: f32,
}

/// Places elements one after the other.
struct Flow<'a, 'b> {
    p: &'a Painter<'b>,
    base: &'a Base,
    doc: Doc,
    width: f32,
    /// Is it a document within a line or a table?
    inner: bool,
    /// Is it as wide as it can be?
    fill: bool,
    x: f32,
    y: f32,
    /// A margin that may still become part of a larger one.
    margin: f32,
    /// Where the last thing ends that can be seen.
    end: f32,
    /// The line so far: has it begun, its parts above and below the baseline,
    /// and what it began with.
    begun: bool,
    up: f32,
    down: f32,
    from: Marks,
    align: f32,
    inset: f32,
    /// Width of the space that is due before the next word.
    space: f32,
    /// Elements that are still open.
    spans: Vec<Span>,
    /// Those that end in the line.
    ended: Vec<Span>,
    /// A bullet for the next line.
    marker: Option<Piece>,
    baseline: Option<f32>,
    aligned: Vec<Aligned>,
    moved: Vec<(Marks, Marks, (f32, f32))>,
}

impl<'a, 'b> Flow<'a, 'b> {
    fn new(p: &'a Painter<'b>, base: &'a Base, width: f32, inner: bool) -> Self {
        Flow {
            p,
            base,
            doc: Doc::default(),
            width,
            inner,
            fill: base.fill && !inner,
            x: 0.0,
            y: 0.0,
            margin: 0.0,
            end: 0.0,
            begun: false,
            up: 0.0,
            down: 0.0,
            from: Marks::default(),
            align: 0.0,
            inset: 0.0,
            space: 0.0,
            spans: vec![],
            ended: vec![],
            marker: None,
            baseline: None,
            aligned: vec![],
            moved: vec![],
        }
    }

    fn font(&self, l: &Look) -> FontId {
        let family = if l.family == Family::Code { self.base.mono.clone() } else { String::new() };
        self.p.backend.font(&FontSpec { family, size: l.size, bold: l.bold, italic: l.italic })
    }

    /// Do margins at the top and bottom count?
    fn margins(&self) -> bool {
        self.inner || self.base.margins
    }

    /// Something is about to be placed, so the margin before it is final.
    fn settle(&mut self) {
        if self.y > 0.0 || self.margins() {
            self.y += self.margin;
        }
        self.margin = 0.0;
    }

    /// Makes room in the line above and below its baseline.
    fn room(&mut self, e: &Element, up: f32, down: f32) {
        if !self.begun {
            self.settle();
            (self.begun, self.up, self.down) = (true, up, down);
            (self.align, self.inset) = (e.look.align.0, self.width - e.right);
            if let Some(m) = self.marker.take() {
                self.room_for_text(e);
                self.doc.pieces.push(m);
            }
        }
        (self.up, self.down) = (self.up.max(up), self.down.max(down));
    }

    fn room_for_text(&mut self, e: &Element) {
        let l = &e.look;
        // Larger text needs higher lines.
        let own = self.base.line.map(|h| h * l.size / self.base.size);
        let h = l.line.or(own).unwrap_or(l.size * 1.4);
        let m = self.p.backend.metrics(self.font(l));
        let up = (h + m.ascent - m.descent) / 2.0;
        self.room(e, up, h - up);
    }

    /// Ends the line and lines up what is on it.
    fn finish(&mut self, left: f32) {
        let (top, h, baseline) = (self.y, self.up + self.down, self.y + self.up);
        let (doc, from) = (&mut self.doc, self.from);
        let has_text = doc.pieces.len() > from[0];
        for d in &mut doc.pieces[from[0]..] {
            (d.r.y, d.r.h, d.baseline) = (top, h, baseline);
        }
        doc.pictures[from[1]..].iter_mut().for_each(|i| i.r.y += baseline);
        doc.boxes[from[2]..].iter_mut().for_each(|b| b.y += baseline);
        let p = self.p;
        let place = |s: &mut Shape, font: FontId| {
            let m = p.backend.metrics(font);
            // Without any text the line decides about the height.
            let (up, down) = match has_text {
                true => (baseline - m.ascent, baseline + m.descent),
                false => (top, top + h),
            };
            let (a, b) = (s.sides.inner(0), s.sides.inner(2));
            (s.r.y, s.r.h) = (up - a, down - up + a + b);
        };
        let mut spans = Vec::new();
        for s in self.ended.drain(..) {
            place(&mut doc.shapes[s.shape], s.font);
            spans.push(s.shape);
        }
        // Others go on in the next line, so they have no edge between.
        for s in &mut self.spans {
            let next = doc.shapes.len();
            let shape = &mut doc.shapes[s.shape];
            shape.r = Rect::new(s.x, 0.0, (self.x - s.x).max(0.0), 0.0);
            place(shape, s.font);
            let mut sides = shape.sides.clone();
            for (sides, i, corners) in [(&mut shape.sides, 1, [1, 2]), (&mut sides, 3, [0, 3])] {
                sides.solid[i] = false;
                corners.iter().for_each(|c| sides.radius[*c] = 0.0);
            }
            spans.push(s.shape);
            doc.shapes.push(Shape { r: Rect::default(), right: None, sides });
            (s.shape, s.x) = (next, left);
        }
        let to = doc.marks();
        if self.align > 0.0 {
            let (end, inset, align) = (self.x, self.inset, self.align);
            self.aligned.push(Aligned { from, to, spans, end, inset, align });
        }
        self.from = to;
        self.y += h;
        (self.end, self.baseline) = (self.y, Some(baseline));
        (self.x, self.begun, self.space) = (left, false, 0.0);
    }

    fn finish_if_begun(&mut self, left: f32) {
        if self.begun {
            self.finish(left);
        }
        (self.x, self.space) = (left, 0.0);
    }

    fn widen(&mut self, e: &Element) {
        self.doc.width = self.doc.width.max(self.x + self.width - e.right);
    }

    /// The space that is due before something that is not text.
    fn leave_space(&mut self, e: &Element) {
        let space = std::mem::take(&mut self.space);
        if self.x > e.left {
            self.x += space;
        }
    }

    fn open(&mut self, name: Name, look: Look, sides: Sides, (left, right): (f32, f32)) -> Element {
        let from = self.doc.marks();
        let mut e = Element { from, left, right, ..Element::new(name, look, sides) };
        let s = &e.sides;
        let shape = |sides: &Sides| Shape { r: Rect::default(), right: None, sides: sides.clone() };
        if s.display == Display::Block {
            self.finish_if_begun(left);
            // Only margins of neighbors become one.
            self.margin = self.margin.max(s.margin[0]);
            self.settle();
            if s.is_visible() {
                e.shape = Some(from[3]);
                let r = Rect::new(left + s.margin[3], self.y, 0.0, 0.0);
                let inset = self.width - right + s.margin[1];
                self.doc.shapes.push(Shape { r, right: Some(inset), ..shape(s) });
            }
            self.y += s.inner(0);
            e.left += s.margin[3] + s.inner(3);
            e.right = (e.right - s.margin[1] - s.inner(1)).max(e.left + 20.0);
            self.x = e.left;
        } else if s.margin[3] + s.inner(3) > 0.0 || s.is_visible() {
            self.leave_space(&e);
            self.x += e.sides.margin[3];
            if e.sides.is_visible() {
                e.span = true;
                self.doc.shapes.push(shape(&e.sides));
                self.spans.push(Span { shape: from[3], x: self.x, font: self.font(&e.look) });
            }
            self.x += e.sides.inner(3);
        }
        e
    }

    fn close(&mut self, e: &Element, parent_left: f32) {
        let s = &e.sides;
        if s.display == Display::Block {
            if self.marker.is_some() && e.name.tag == "li" {
                self.room_for_text(e);
            }
            self.finish_if_begun(parent_left);
            self.settle();
            self.y += s.inner(2);
            if let Some(i) = e.shape {
                self.doc.shapes[i].r.h = self.y - self.doc.shapes[i].r.y;
                self.x = e.left;
                self.widen(e);
                self.x = parent_left;
            }
            if e.shape.is_some() || s.inner(2) > 0.0 {
                self.end = self.y;
            }
            self.margin = s.margin[2];
        } else {
            self.x += s.inner(1);
            if let Some(span) = e.span.then(|| self.spans.pop()).flatten() {
                self.doc.shapes[span.shape].r = Rect::new(span.x, 0.0, self.x - span.x, 0.0);
                self.ended.push(span);
                self.room_for_text(e);
            }
            self.x += s.margin[1];
            self.widen(e);
        }
        if s.shift() != (0.0, 0.0) {
            self.moved.push((e.from, self.doc.marks(), s.shift()));
        }
    }

    fn piece(&self, e: &Element, x: f32, w: f32, text: String) -> Piece {
        let l = &e.look;
        Piece {
            r: Rect::new(x, 0.0, w, 0.0),
            baseline: 0.0,
            text,
            font: self.font(l),
            color: l.color,
            underline: l.underline,
            strike: l.strike,
            link: l.link.clone(),
        }
    }

    fn put(&mut self, e: &Element, x: f32, w: f32, text: String) {
        self.room_for_text(e);
        let piece = self.piece(e, x, w, text);
        self.doc.pieces.push(piece);
    }

    /// Puts a bullet or number left of the first line of an element.
    fn mark(&mut self, e: &Element, text: String) {
        let w = self.p.text_width(self.font(&e.look), &text);
        let piece = self.piece(e, e.left - w - 8.0, w, text);
        self.marker = Some(Piece { underline: false, strike: false, link: None, ..piece });
    }

    fn text(&mut self, e: &Element, text: &str) {
        match e.look.space {
            Space::Normal => self.words(e, text, true),
            Space::NoWrap => self.words(e, text, false),
            Space::Pre => self.lines(e, text, false),
            Space::PreWrap => self.lines(e, text, true),
        }
    }

    /// Text with all its spaces and line breaks.
    fn lines(&mut self, e: &Element, text: &str, wrap: bool) {
        let font = self.font(&e.look);
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.room_for_text(e);
                self.finish(e.left);
            }
            let line = line.trim_end_matches('\r').replace('\t', "    ");
            let (mut run, mut start) = (String::new(), self.x);
            let mut add = |flow: &mut Self, part: &str| {
                let fits = |w: f32| flow.x + w <= e.right || flow.x <= e.left;
                if wrap && !fits(flow.p.text_width(font, part.trim_end_matches(' '))) {
                    if !run.is_empty() {
                        flow.put(e, start, flow.x - start, std::mem::take(&mut run));
                    }
                    // Without the space at the end, which may be outside.
                    flow.x = flow.x.min(e.right);
                    flow.widen(e);
                    flow.finish(e.left);
                    start = flow.x;
                }
                run.push_str(part);
                flow.x += flow.p.text_width(font, part);
            };
            match wrap {
                true => line.split_inclusive(' ').for_each(|word| add(self, word)),
                false => add(self, &line),
            }
            if !run.is_empty() {
                self.put(e, start, self.x - start, run);
                self.widen(e);
            }
        }
    }

    /// Text where blanks only separate words.
    fn words(&mut self, e: &Element, text: &str, wrap: bool) {
        let font = self.font(&e.look);
        let mut run = String::new();
        let mut start = self.x;
        let blank = |c: char| c.is_ascii_whitespace();
        let gap_width = self.p.backend.advance(font, " ");
        // Has the line room for this text already?
        let mut has_room = false;
        for word in text.split_inclusive(blank) {
            let bare = word.trim_end_matches(blank);
            if !bare.is_empty() {
                let w = self.p.text_width(font, bare);
                let gap = if self.x > e.left { self.space } else { 0.0 };
                if wrap && self.x + gap + w > e.right && self.x > e.left {
                    if !run.is_empty() {
                        self.put(e, start, self.x - start, std::mem::take(&mut run));
                    }
                    self.finish(e.left);
                    (start, has_room) = (self.x, false);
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
                self.space = 0.0;
                if !std::mem::replace(&mut has_room, true) {
                    self.room_for_text(e);
                }
                self.widen(e);
            }
            // It is as wide as in the text that it follows.
            if bare.len() < word.len() && self.space == 0.0 {
                self.space = gap_width;
            }
        }
        if !run.is_empty() {
            self.put(e, start, self.x - start, run);
        }
    }

    /// Finds a place in the line for something `w` wide, and returns its left.
    fn next(&mut self, e: &Element, w: f32) -> f32 {
        self.leave_space(e);
        let wraps = matches!(e.look.space, Space::Normal | Space::PreWrap);
        if wraps && self.x + w > e.right && self.x > e.left {
            self.finish_if_begun(e.left);
        }
        let x = self.x;
        self.x += w;
        self.widen(e);
        x
    }

    /// `width` and `height` are attributes, which a style goes before. Returns
    /// whether there is something to show.
    fn picture(&mut self, e: &Element, source: &str, width: &str, height: &str) -> bool {
        let natural = draw::picture_size(self.p, source);
        let given = |i: usize, v: &str| {
            let own = || length(v, e.look.size, self.base.size);
            e.sides.size[i].or_else(own).filter(|n| *n > 0.0)
        };
        let (mut w, mut h) = match (given(0, width), given(1, height), natural) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some(n)) => (w, w * n.1 / n.0.max(1.0)),
            (None, Some(h), Some(n)) => (h * n.0 / n.1.max(1.0), h),
            (_, _, Some(n)) => n,
            _ => return false,
        };
        let [top, right, bottom, left] = e.sides.margin;
        let room = e.right - e.left - left - right;
        if e.sides.fit && w > room && room > 0.0 {
            (w, h) = (room, h * room / w);
        }
        let x = self.next(e, left + w + right) + left;
        self.room(e, h + bottom + top, 0.0);
        let from = self.doc.marks();
        let r = Rect::new(x, -h - bottom, w, h);
        self.doc.pictures.push(Picture { r, source: source.into(), link: e.look.link.clone() });
        self.moved.push((from, self.doc.marks(), e.sides.shift()));
        true
    }

    /// `baseline` is that of the last line in the document.
    fn boxed(&mut self, parent: &Element, doc: Doc, baseline: f32) {
        let x = self.next(parent, doc.width);
        self.room(parent, baseline, doc.height - baseline);
        self.doc.boxes.push(Boxed { x, y: -baseline, doc });
    }

    /// The document and the baseline of its last line.
    fn done(mut self) -> (Doc, f32) {
        self.settle();
        let height = if self.margins() { self.y } else { self.end };
        let mut doc = self.doc;
        doc.height = height;
        let mut edge = doc.width;
        if self.fill {
            // What is too long does not make other things wider.
            edge = self.width;
            doc.width = doc.width.max(edge);
        }
        for s in &mut doc.shapes {
            if let Some(right) = s.right {
                s.r.w = (edge - right - s.r.x).max(0.0);
            }
        }
        for a in self.aligned {
            let by = ((edge - a.inset - a.end) * a.align).max(0.0);
            // Blocks that began before the line stay where they are.
            let (mut from, mut to) = (a.from, a.to);
            (from[3], to[3]) = (0, 0);
            doc.shift(from, to, (by, 0.0));
            a.spans.iter().for_each(|i| doc.shapes[*i].r.x += by);
        }
        for (from, to, by) in self.moved {
            doc.shift(from, to, by);
        }
        let baseline = self.baseline.unwrap_or(doc.height);
        (doc, baseline)
    }
}

/// Elements that are open, and the documents that they are in.
struct Layout<'a, 'b> {
    p: &'a Painter<'b>,
    base: &'a Base,
    rules: &'a [Rule],
    vars: &'a Vars,
    /// Text without any style.
    plain: Look,
    /// A class of the root: `dark` or `light`.
    mode: &'static str,
    has_body: bool,
    background: Option<Color>,
    flows: Vec<Flow<'a, 'b>>,
    stack: Vec<Element>,
    /// An end of a tag closes only elements after this one.
    floor: usize,
}

impl<'a, 'b> Layout<'a, 'b> {
    /// Where things are placed now, and the element that they are in.
    fn now(&mut self) -> (&mut Flow<'a, 'b>, &Element) {
        let flow = self.flows.last_mut().expect("has the document");
        (flow, self.stack.last().expect("has the root"))
    }

    /// Finds out what an element looks like.
    fn element(&mut self, tag: &str, attrs: &[(&str, &str)]) -> Element {
        let get = |k: &str| attribute(attrs, k);
        let mut name = Name {
            tag: tag.to_owned(),
            classes: get("class").split_ascii_whitespace().map(str::to_owned).collect(),
            id: get("id").to_owned(),
        };
        if tag == "html" {
            name.classes.push(self.mode.to_owned());
        }
        let mut l = self.stack.last().map_or_else(|| self.plain.clone(), |e| e.look.clone());
        l.around = l.size;
        let mut s = Sides::default();
        defaults(&mut l, &mut s, tag);
        if tag == if self.has_body { "body" } else { "html" } {
            s.margin = self.base.body;
        }
        if tag == "a" {
            let text = |k: &str| remex_config::xml::unescape(get(k));
            l.link = Some(Rc::new(Link { href: text("href"), title: text("title") }));
            l.underline = true;
            l.color = Color::eval("var(--bluish)", self.vars).unwrap_or(l.color);
        }
        let fits = |r: &&Rule| r.matches(self.stack.iter().map(|e| &e.name), &name);
        for r in self.rules.iter().filter(fits) {
            apply(&mut l, &mut s, &r.props, self.vars, self.base.size);
        }
        apply(&mut l, &mut s, &declarations(get("style")), self.vars, self.base.size);
        if matches!(tag, "body" | "html") {
            self.background = s.background.take().or(self.background);
        }
        s.colors.iter_mut().for_each(|c| *c = c.or(Some(l.color)));
        if l.hidden {
            s = Sides::default();
        }
        let count = get("start").parse().map_or(0, |n: i64| n.saturating_sub(1));
        Element { count, ..Element::new(name, l, s) }
    }

    fn open(&mut self, e: Element) {
        let Element { name, look, mut sides, count, .. } = e;
        let flow = self.flows.last_mut().expect("has the document");
        let mut edges = self.stack.last().map_or((0.0, flow.width), |e| (e.left, e.right));
        let boxed = sides.display == Display::Boxed;
        if boxed {
            edges = (0.0, edges.1 - edges.0);
            sides.display = Display::Block;
            let inner = Flow::new(flow.p, flow.base, edges.1, true);
            self.flows.push(inner);
        }
        let mut marker = None;
        if name.tag == "li" && !look.hidden {
            let number = self.stack.last_mut().map_or(1, |list| {
                list.count = list.count.saturating_add(1);
                list.count
            });
            marker = look.marker.map(|c| if c == '1' { format!("{number}.") } else { c.into() });
        }
        let outer = self.flows.len() == 1;
        let flow = self.flows.last_mut().expect("has the document");
        let mut e = Element { boxed, count, ..flow.open(name, look, sides, edges) };
        if let Some(text) = marker {
            flow.mark(&e, text);
        }
        if outer && !e.name.id.is_empty() {
            e.anchor = Some(flow.doc.anchors.len());
            flow.doc.anchors.push((e.name.id.clone(), flow.y, flow.y));
        }
        self.stack.push(e);
    }

    fn close(&mut self) {
        let Some(e) = self.stack.pop() else { return };
        let flow = self.flows.last_mut().expect("has the document");
        if !e.boxed {
            flow.close(&e, self.stack.last().map_or(0.0, |e| e.left));
            if let Some(i) = e.anchor {
                flow.doc.anchors[i].2 = flow.y;
            }
            return;
        }
        flow.close(&e, 0.0);
        let (doc, baseline) = self.flows.pop().expect("was just there").done();
        let (flow, parent) = self.now();
        flow.boxed(parent, doc, baseline);
    }

    fn run(&mut self, tokens: &[Token]) {
        let mut in_style = false;
        let mut i = 0;
        while let Some(t) = tokens.get(i) {
            i += 1;
            match t {
                Token::Open("style", ..) => in_style = true,
                Token::Close("style") => in_style = false,
                Token::Text(_) if in_style => {}
                Token::Open("br", ..) => {
                    let (flow, e) = self.now();
                    if !e.look.hidden {
                        flow.room_for_text(e);
                        flow.finish(e.left);
                    }
                }
                Token::Open("html", ..) if !self.stack.is_empty() => {}
                Token::Open("img", attrs, _) => {
                    let e = self.element("img", attrs);
                    if e.look.hidden {
                        continue;
                    }
                    let (flow, parent) = self.now();
                    let e = Element { left: parent.left, right: parent.right, from: parent.from, ..e };
                    let get = |k: &str| attribute(attrs, k);
                    if !flow.picture(&e, get("src"), get("width"), get("height")) {
                        flow.text(&e, &remex_config::xml::unescape(get("alt")));
                    }
                }
                Token::Open(tag, attrs, alone) => {
                    let e = self.element(tag, attrs);
                    self.open(e);
                    if *alone || ALONE.contains(tag) {
                        self.close();
                    } else if *tag == "table" && self.flows.len() <= table::DEPTH {
                        i += self.table(&tokens[i..]);
                    }
                }
                Token::Close(tag) => {
                    // The root stays until the end.
                    let at = self.stack.iter().rposition(|e| e.name.tag == *tag);
                    if let Some(i) = at.filter(|i| *i > self.floor) {
                        while self.stack.len() > i {
                            self.close();
                        }
                    }
                }
                Token::Text(text) => {
                    let (flow, e) = self.now();
                    if !e.look.hidden {
                        flow.text(e, &remex_config::xml::unescape(text));
                    }
                }
            }
        }
    }
}

fn attribute<'t>(attrs: &[(&str, &'t str)], name: &str) -> &'t str {
    attrs.iter().find(|a| a.0 == name).map_or("", |a| a.1)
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
    let rules = css::parse(&css);
    let mut vars = scheme.vars();
    let own = || rules.iter().flat_map(|r| r.props.iter()).filter(|(k, _)| k.starts_with("--"));
    let mut more;
    if own().next().is_some() {
        more = vars.clone();
        more.extend(own().cloned());
        vars = &more;
    }
    let plain = Look {
        color: scheme.foreground(),
        size: base.size,
        around: base.size,
        line: None,
        bold: false,
        italic: false,
        underline: false,
        strike: false,
        family: if base.code { Family::Code } else { Family::System },
        link: None,
        space: Space::Normal,
        align: Align(0.0),
        marker: Some('•'),
        hidden: false,
    };
    let mut all = Layout {
        p,
        base,
        rules: &rules,
        vars,
        plain,
        mode: if scheme.is_dark() { "dark" } else { "light" },
        has_body: tokens.iter().any(|t| matches!(t, Token::Open("body", ..))),
        background: None,
        flows: vec![Flow::new(p, base, base.width, false)],
        stack: vec![],
        floor: 0,
    };
    let explicit = tokens.iter().find_map(|t| match t {
        Token::Open("html", attrs, _) => Some(attrs.clone()),
        _ => None,
    });
    all.run(&[Token::Open("html", explicit.unwrap_or_default(), false)]);
    all.run(&tokens);
    while !all.stack.is_empty() {
        all.close();
    }
    let (mut doc, _) = all.flows.pop().expect("has the document").done();
    doc.background = all.background;
    doc
}
