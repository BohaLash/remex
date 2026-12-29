//! Drawing a view: text, gutter, selections, minimap and scroll bars.

use crate::html;
use crate::paint::{self, Painter};
use crate::scene::{FontId, FontSpec, Rect};
use crate::ui::{Carets, Source, Target, Ui};
use remex_config::{Settings, Value};
use remex_editor::cmd_diff::{self, Hunk};
use remex_editor::cmd_select::Brackets;
use remex_editor::find::{FindFlags, Finder};
use remex_editor::highlight::{Highlighter, LineSpans, Part};
use remex_editor::layout::GlyphKind;
use remex_editor::phantom::{Phantom, Place};
use remex_editor::spell;
use remex_editor::view::region_flags as rf;
use remex_editor::{App, Region, ViewId, WindowId};
use remex_text::Rope;
use remex_theme::{Attrs, Color, ColorScheme, Style};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Things that depend on text and selection and take a while to find.
#[derive(Default)]
pub struct ViewCache {
    /// How far it was scrolled in the last frame.
    pub(crate) place: Option<(f32, f64)>,
    brackets: Option<(u64, usize, Option<(usize, usize)>)>,
    bracket_search: Brackets,
    hunks: Option<((u64, u64), Rc<Vec<Hunk>>)>,
    minimap: Minimap,
    phantoms: Phantoms,
    pub page: Option<crate::page::Laid>,
}

/// The phantoms of a view by their content, laid out for some look.
#[derive(Default)]
struct Phantoms {
    base: Option<(Rc<ColorScheme>, html::Base)>,
    docs: HashMap<Rc<str>, Rc<html::Doc>>,
    /// Those for an older look, which are used until there is time.
    old: HashMap<Rc<str>, Rc<html::Doc>>,
}

/// Space around phantoms: above and below, and at the sides of inline ones.
const AROUND: (f32, f32, f32) = (2.0, 4.0, 5.0);

/// Finds out how large phantoms are, those on the screen first.
fn measure_phantoms(
    ui: &mut Ui,
    p: &Painter,
    app: &mut App,
    v: ViewId,
    scheme: &Rc<ColorScheme>,
    width: f32,
) {
    let view = app.view(v);
    let cache = &mut ui.views.entry(v).or_default().phantoms;
    if view.phantoms().is_empty() {
        *cache = Phantoms::default();
        return;
    }
    let base = html::Base {
        mono: mono_family(&view.settings),
        size: view.settings.float("font_size", 12.0) as f32,
        code: true,
        line: Some(view.line_height()),
        margins: true,
        body: [0.0; 4],
        width: width.floor(),
        fill: false,
    };
    if !cache.base.as_ref().is_some_and(|(s, b)| Rc::ptr_eq(s, scheme) && *b == base) {
        cache.old.extend(cache.docs.drain());
        cache.base = Some((scheme.clone(), base.clone()));
    }
    let rope = &app.buffer(v).rope;
    let seen = view.visible_range(rope);
    let is_new = |c: &Phantoms, p: &Phantom| p.size.is_none() || !c.docs.contains_key(&p.html);
    let mut todo: Vec<&Phantom> = view.phantoms().iter().filter(|p| is_new(cache, p)).collect();
    if todo.is_empty() {
        cache.old.clear();
        if cache.docs.len() > view.phantoms().len() * 2 + 32 {
            let used: HashSet<&Rc<str>> = view.phantoms().iter().map(|p| &p.html).collect();
            cache.docs.retain(|html, _| used.contains(html));
        }
        return;
    }
    todo.sort_by_key(|p| !seen.contains(&p.region.begin()));
    let begin = Instant::now();
    let mut sizes = HashMap::new();
    for phantom in todo {
        if begin.elapsed() > Duration::from_millis(4) {
            ui.moving = true;
            break;
        }
        let doc = (cache.docs.entry(phantom.html.clone()))
            .or_insert_with(|| Rc::new(html::layout(p, &phantom.html, scheme, &base)));
        let size = match phantom.place {
            Place::Inline => ((doc.width + AROUND.1 + AROUND.2).ceil(), doc.height),
            _ => (doc.width, doc.height + AROUND.0 * 2.0),
        };
        if phantom.size != Some(size) {
            sizes.insert(phantom.id, size);
        }
    }
    if !sizes.is_empty() {
        let (view, b) = app.both(v);
        view.phantoms_measured(&b.rope, &sizes);
    }
}

fn phantoms(ui: &mut Ui, p: &mut Painter, app: &App, v: ViewId, rows: &[Row], x: f32, h: f32) {
    let view = app.view(v);
    let Some(cache) = ui.views.get(&v).map(|c| &c.phantoms) else { return };
    let doc = |html: &Rc<str>| cache.docs.get(html).or_else(|| cache.old.get(html)).cloned();
    let mut found = Vec::new();
    let mut inline = HashMap::new();
    for row in rows {
        let sub = if row.layout.giant.is_some() { 0 } else { row.sub };
        for g in row.layout.row_glyphs(sub) {
            if let GlyphKind::Phantom(id) = g.kind {
                inline.insert(id, (g.x, row.y));
            }
        }
    }
    for a in view.phantoms() {
        let at = match a.place {
            Place::Inline => inline.get(&a.id).copied(),
            _ => a.under.and_then(|(row, dy)| {
                let row = rows.iter().find(|r| r.row == row)?;
                let left = if a.place == Place::Block { 0.0 } else { row.extent_at(a.region.begin()) };
                Some((left, row.y + h + dy + AROUND.0))
            }),
        };
        if let (Some((left, top)), Some(doc)) = (at, doc(&a.html)) {
            // Small ones are in the middle of the row.
            let (left, top) = match a.place {
                Place::Inline => (left + AROUND.1, top + ((h - doc.height) / 2.0).max(0.0)),
                _ => (left, top),
            };
            found.push((a.id, doc, x + left, top));
        }
    }
    for (id, doc, x, y) in found {
        if let Some(c) = doc.background {
            p.rect(Rect::new(x, y, doc.width, doc.height), c);
        }
        for (r, link) in html::draw(p, &doc, x, y) {
            ui.hit(r.intersect(&p.clip()), Target::Link(Source::Phantom(v, id), link));
        }
    }
}

/// Rows of the minimap that are built together.
const BLOCK: usize = 64;

/// A picture of the text in blocks, which are built one by one, so that no
/// frame has to wait for all of them. An edit concerns only a block or two.
#[derive(Default)]
struct Minimap {
    scheme: Option<Rc<ColorScheme>>,
    /// By part of the text and number in it.
    blocks: HashMap<(u64, usize), Block>,
}

struct Block {
    /// What it shows: the stamp of the part, the look of the view, and rows.
    key: (u64, u64, usize),
    /// Were the colors known?
    colored: bool,
    bars: Vec<Bar>,
}

/// Part of a line in the minimap: row, columns, and color.
#[derive(Clone, Copy)]
struct Bar(u32, f32, f32, Color);

pub struct Fonts {
    variants: [FontId; 4],
    ligatures: bool,
}

impl Fonts {
    pub fn new(p: &Painter, app: &App, v: ViewId) -> Fonts {
        let s = &app.view(v).settings;
        let family = mono_family(s);
        let size = s.float("font_size", 12.0) as f32;
        let options = s.strings("font_options");
        let has = |o: &str| options.iter().any(|x| x == o);
        let font = |bold: bool, italic: bool| {
            let (bold, italic) = (bold && !has("no_bold"), italic && !has("no_italic"));
            p.backend.font(&FontSpec { family: family.clone(), size, bold, italic })
        };
        Fonts {
            variants: [font(false, false), font(true, false), font(false, true), font(true, true)],
            ligatures: !has("no_liga") && !has("no_calt"),
        }
    }

    pub fn regular(&self) -> FontId {
        self.variants[0]
    }

    fn of(&self, s: &Style) -> FontId {
        self.variants[usize::from(s.bold) + usize::from(s.italic) * 2]
    }
}

#[derive(Clone, Copy, Default)]
pub struct Look {
    pub focused: bool,
    pub minimap: bool,
    /// Draw the background; inputs have one of the theme.
    pub filled: bool,
}

/// Views without a font of their own use the monospaced one of the system.
pub fn mono_family(s: &Settings) -> String {
    s.str("font_face").filter(|f| !f.is_empty()).unwrap_or("monospace").to_owned()
}

/// The color scheme of a view. Inputs may have one that fits the theme.
pub fn scheme_of(app: &App, v: ViewId) -> Rc<ColorScheme> {
    let view = app.view(v);
    if view.element.as_deref().is_some_and(|e| !e.starts_with("output.") && e != "console") {
        let theme = app.prefs.resolve_auto(&view.settings, "theme");
        let name = theme.rsplit('/').next().unwrap_or("").trim_end_matches(".sublime-theme");
        let own = app.prefs.settings_file(&format!("Widget - {name}.sublime-settings"));
        if let Some(s) = own.get("color_scheme").and_then(Value::as_str)
            && let Some(s) = app.prefs.scheme_named(s)
        {
            return s;
        }
    }
    app.prefs.scheme(&view.settings)
}

/// The line before the first one: no position is inside.
#[allow(clippy::reversed_empty_ranges)]
const NOWHERE: Range<usize> = usize::MAX..0;

/// Colors of a line while going through it.
struct Colors<'a> {
    /// What plugins color, in order.
    own: Vec<(Range<usize>, Rc<Style>)>,
    own_next: usize,
    highlighter: &'a mut Highlighter,
    scheme: &'a ColorScheme,
    rope: &'a Rope,
    line: Range<usize>,
    spans: Option<(LineSpans, usize)>,
    next: usize,
    until: usize,
    style: Rc<Style>,
    root: Rc<Style>,
}

impl<'a> Colors<'a> {
    fn new(highlighter: &'a mut Highlighter, scheme: &'a ColorScheme, rope: &'a Rope) -> Colors<'a> {
        let root = scheme.style(highlighter.root_scope());
        Colors {
            own: Vec::new(),
            own_next: 0,
            highlighter,
            scheme,
            rope,
            line: NOWHERE,
            spans: None,
            next: 0,
            until: 0,
            style: root.clone(),
            root,
        }
    }

    /// The style at a position. Positions have to grow within a line.
    fn at(&mut self, at: usize) -> &Rc<Style> {
        if at < self.line.start || at > self.line.end || self.line.start > self.line.end {
            let n = self.rope.byte_to_line(at);
            self.line = self.rope.line_range(n);
            self.spans = self.highlighter.spans(self.rope, n);
            (self.next, self.until) = (0, self.line.start);
        }
        while at >= self.until {
            let span = self.spans.as_ref().and_then(|(s, i)| s.get(*i)?.get(self.next).copied());
            match span {
                Some(s) => {
                    self.until = self.line.start + s.end as usize;
                    self.style = self.scheme.style(s.scopes);
                    self.next += 1;
                }
                None => {
                    self.until = usize::MAX;
                    self.style = self.root.clone();
                }
            }
        }
        while self.own.get(self.own_next).is_some_and(|o| o.0.end <= at) {
            self.own_next += 1;
        }
        match self.own.get(self.own_next) {
            Some((r, style)) if r.start <= at => style,
            _ => &self.style,
        }
    }
}

/// The regions of plugins that color the text between two places, in order.
/// Scopes without a color leave it as it is.
fn own_colors(app: &App, v: ViewId, s: &ColorScheme, rows: &[Row]) -> Vec<(Range<usize>, Rc<Style>)> {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return vec![] };
    let mut out = Vec::new();
    for set in app.view(v).regions.values().filter(|s| s.flags & rf::COLOR_TEXT != 0) {
        let style = s.style(remex_syntax::ScopeStack::parse(&set.scope));
        if style.fg == s.foreground() && !style.bold && !style.italic {
            continue;
        }
        let from = set.regions.partition_point(|r| r.end() <= first.range.start);
        let seen = set.regions[from..].iter().take_while(|r| r.begin() < last.range.end);
        out.extend(seen.filter(|r| !r.is_empty()).map(|r| (r.range(), style.clone())));
    }
    out.sort_by_key(|o: &(Range<usize>, _)| o.0.start);
    out
}

/// One row on the screen.
struct Row {
    y: f32,
    /// Number in the view.
    row: usize,
    line: usize,
    sub: usize,
    layout: Rc<remex_editor::layout::LineLayout>,
    range: Range<usize>,
    end_x: f32,
    /// Is it the last row of its line?
    ends: bool,
}

impl Row {
    fn extent_at(&self, at: usize) -> f32 {
        self.layout.locate(at).1
    }

    /// Horizontal extent of a range within the row.
    fn extent(&self, a: usize, b: usize, newline: f32) -> Option<(f32, f32)> {
        let whole_line = self.ends && b > self.range.end && a <= self.range.end;
        if a > self.range.end || b < self.range.start || (a == self.range.end && !self.ends) {
            return None;
        }
        let x = |at: usize| {
            if at >= self.range.end { self.end_x } else { self.layout.locate(at).1 }
        };
        let (x0, x1) = (x(a.max(self.range.start)), x(b.min(self.range.end)));
        Some((x0, if whole_line { x1 + newline } else { x1 }))
    }
}

fn rows(app: &App, v: ViewId, rope: &Rope, top: f32) -> Vec<Row> {
    let view = app.view(v);
    let mut out = Vec::new();
    for row in view.visible_rows() {
        let (line, sub_row) = view.line_at_row(row);
        let (layout, sub) = view.layout(rope, line, sub_row);
        let glyphs = layout.row_glyphs(sub);
        let start = layout.rows[sub].at;
        let end = layout.rows.get(sub + 1).map_or(layout.range.end, |r| r.at);
        let giant_last = layout.giant.is_none_or(|n| sub_row + 1 >= n);
        let end = if layout.giant.is_some() { glyphs.last().map_or(end, |g| g.at + g.len) } else { end };
        out.push(Row {
            y: top + (view.row_top(row) - view.shown_y) as f32,
            row,
            line,
            sub: sub_row,
            range: start..end,
            end_x: glyphs.last().map_or(0.0, |g| g.x + g.width),
            ends: sub + 1 == layout.rows.len() && giant_last,
            layout,
        });
    }
    out
}

/// Width of the gutter in points.
fn gutter_width(app: &App, v: ViewId, em: f32) -> f32 {
    let (view, b) = (app.view(v), app.buffer(v));
    let s = &view.settings;
    if !s.bool("gutter", true) {
        return s.float("margin", 4.0) as f32;
    }
    let mut w = s.float("margin", 4.0) as f32 + 14.0;
    if s.bool("line_numbers", true) {
        let digits = b.rope.line_count().to_string().len().max(2);
        w += digits as f32 * em + 6.0;
    }
    if s.bool("fold_buttons", true) {
        w += 14.0;
    }
    w + 6.0
}

pub fn draw(ui: &mut Ui, p: &mut Painter, app: &mut App, w: WindowId, v: ViewId, r: Rect, look: Look) {
    if app.is_page(v) {
        return crate::page::draw(ui, p, app, v, r);
    }
    let scheme = scheme_of(app, v);
    let em = app.view(v).measure().em();
    let h = app.view(v).line_height();
    let widget = app.view(v).is_widget();
    let mut area = r;
    if look.filled {
        p.rect(r, scheme.background());
    }
    let minimap_w = if look.minimap { (r.w * 0.16).clamp(40.0, 110.0) } else { 0.0 };
    let minimap = area.cut_right(minimap_w);
    let gutter = area.cut_left(gutter_width(app, v, em));
    let mut text = area;
    text.w = (text.w - 4.0).max(1.0);

    // Sizes may have changed since the last frame.
    {
        let (view, b) = app.both(v);
        view.origin = (text.x, text.y);
        if view.size != (text.w, r.h) {
            let had = view.size;
            view.size = (text.w, r.h);
            view.update_layout(&b.rope);
            if had == (800.0, 600.0) && !view.selection.first().is_empty() {
                view.show(&b.rope, view.selection.first().b, false);
            }
        }
    }
    measure_phantoms(ui, p, app, v, &scheme, text.w);
    cmd_diff::refresh(app, v);
    {
        let (view, b) = app.both(v);
        let rows = view.visible_rows();
        view.discover_giants(&b.rope, rows);
        ui.moving |= view.animate(p.animations.seconds);
        ui.placed(v, (view.scroll.0, view.shown_y));
    }
    app.highlight_visible(v, Duration::from_millis(if widget { 1 } else { 4 }));
    let rope = app.rope(v);
    let rows = rows(app, v, &rope, r.y);
    let old = old_rows(app, v, r);
    let fonts = Fonts::new(p, app, v);
    let scroll_x = app.view(v).scroll.0;
    let x0 = text.x - scroll_x;
    ui.hit(r, Target::Text(v));

    let mut clip = text;
    (clip.x, clip.w) = (clip.x - 1.0, clip.w + 5.0);
    p.clipped(clip, |p| {
        line_highlight(p, app, v, &scheme, &rows, r, h, look);
        change_colors(p, app, v, &scheme, &rows, &old, r, x0, h, em);
        indent_guides(p, app, v, &scheme, &rows, &rope, x0, h, em);
        rulers(p, app, v, &scheme, x0, r, em);
        regions(p, app, v, &scheme, &rows, x0, h, em, false);
        if !widget {
            matches(p, app, w, v, &scheme, &rows, x0, h, em, &rope);
        }
        selection(p, app, v, &scheme, &rows, x0, h, em, look.focused);
        let own = own_colors(app, v, &scheme, &rows);
        glyphs(p, &mut app.buffer_mut(v).highlighter, &scheme, &rows, &rope, &fonts, x0, h, own);
        old_text(ui, p, app, v, &scheme, &old, &fonts, x0, h);
        if spell::is_on(app, v) {
            misspellings(p, app, v, &scheme, &rows, &fonts, x0, h, em);
        }
        white_space(p, app, v, &scheme, &rows, &rope, x0, h, em);
        regions(p, app, v, &scheme, &rows, x0, h, em, true);
        if look.focused || !widget {
            brackets(ui, p, app, v, &scheme, &rows, x0, h);
        }
        carets(ui, p, app, v, &scheme, x0, r.y, h, em, look.focused);
        phantoms(ui, p, app, v, &rows, x0, h);
        annotations(p, app, v, &scheme, &rows, text, h);
    });
    if gutter.w > 8.0 && !widget {
        draw_gutter(ui, p, app, v, &scheme, &rows, &rope, &fonts, gutter, h, em);
        if !old.is_empty() {
            let x = gutter.right() - diff_width(&scheme) - 2.0;
            let color = diff_color(&scheme, "line_diff_deleted", 0xe0_60_60);
            old.iter().for_each(|(_, row)| p.rect(Rect::new(x, row.y, diff_width(&scheme), h), color));
        }
    }
    if look.minimap {
        draw_minimap(ui, p, app, v, &scheme, &rope, minimap);
    }
    scroll_bars(ui, p, app, v, &scheme, Rect::new(r.x, r.y, r.w, r.h), minimap_w);
}

/// Horizontal extents of the parts of `region` in every row it touches.
fn extents<'a>(rows: &'a [Row], r: &Region, em: f32) -> impl Iterator<Item = (usize, f32, f32)> + use<'a> {
    let (a, b) = (r.begin(), r.end());
    let first = rows.partition_point(|row| row.range.end < a);
    (first..rows.len())
        .take_while(move |i| rows[*i].range.start <= b)
        .filter_map(move |i| rows[i].extent(a, b, em * 0.6).map(|(x0, x1)| (i, x0, x1)))
        .filter(|(_, x0, x1)| x1 > x0)
}

/// Fills or outlines a region as one shape with rounded corners.
#[allow(clippy::too_many_arguments)]
fn blob(
    p: &mut Painter,
    rows: &[Row],
    r: &Region,
    x: f32,
    h: f32,
    em: f32,
    fill: Option<Color>,
    line: Option<Color>,
    radius: f32,
) {
    let parts: Vec<_> = extents(rows, r, em).collect();
    for (n, &(i, x0, x1)) in parts.iter().enumerate() {
        let near = |k: Option<usize>| k.and_then(|k| parts.get(k)).map(|p| (p.1, p.2));
        let (above, below) = (near(n.checked_sub(1)), near(Some(n + 1)));
        let covers = |o: Option<(f32, f32)>, x: f32| o.is_some_and(|(a, b)| a <= x && x <= b);
        let corners = u8::from(!covers(above, x0))
            | u8::from(!covers(above, x1)) << 1
            | u8::from(!covers(below, x0)) << 2
            | u8::from(!covers(below, x1)) << 3;
        let rect = Rect::new(x + x0, rows[i].y, x1 - x0, h);
        if let Some(c) = fill {
            p.corners(rect, c, radius, corners);
        }
        if let Some(c) = line {
            let t = 1.0 / p.scale.max(1.0) * p.scale.min(2.0);
            let t = t.max(1.0 / p.scale);
            p.rect(Rect::new(rect.x, rect.y, t, h), c);
            p.rect(Rect::new(rect.right() - t, rect.y, t, h), c);
            // Edges only where the neighbouring row leaves them open.
            let mut edge = |other: Option<(f32, f32)>, y: f32| match other {
                None => p.rect(Rect::new(rect.x, y, rect.w, t), c),
                Some((a, b)) => {
                    let (a, b) = (x + a, x + b);
                    p.rect(Rect::new(rect.x, y, (a.min(rect.right()) - rect.x).max(0.0), t), c);
                    let from = b.max(rect.x);
                    p.rect(Rect::new(from, y, (rect.right() - from).max(0.0), t), c);
                }
            };
            edge(above, rect.y);
            edge(below, rect.bottom() - t);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn line_highlight(
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    r: Rect,
    h: f32,
    look: Look,
) {
    let view = app.view(v);
    if !view.settings.bool("highlight_line", false) || !look.focused {
        return;
    }
    let color = s.global("line_highlight").unwrap_or(s.foreground().fade(0.05));
    for c in view.selection.iter().take(200) {
        for row in rows.iter().filter(|row| row.layout.range.start <= c.b && c.b <= row.layout.range.end) {
            p.rect(Rect::new(r.x, row.y, r.w, h), color);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn indent_guides(
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    rope: &Rope,
    x: f32,
    h: f32,
    em: f32,
) {
    let view = app.view(v);
    if !view.settings.bool("draw_indent_guides", true) || view.is_widget() {
        return;
    }
    let options = view.settings.strings("indent_guide_options");
    let has = |o: &str| options.iter().any(|x| x == o);
    let tab = view.options.tab_size;
    let columns = |line: usize| {
        let start = rope.line_to_byte(line);
        let text = rope.text(start..rope.line_end(start).min(start + 512));
        let blank = text.trim().is_empty();
        (!blank).then(|| remex_editor::motion::indent_columns(&text, tab))
    };
    // Blank lines continue the guides of the lines around them.
    let mut level: Vec<Option<usize>> = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let same = row.sub > 0 && i > 0;
        level.push(if same { level[i - 1] } else { columns(row.line) });
    }
    let below =
        rows.last().and_then(|r| (r.line + 1..rope.line_count()).take(20).find_map(columns)).unwrap_or(0);
    let mut above = rows.first().and_then(|r| (0..r.line).rev().take(20).find_map(columns)).unwrap_or(0);
    let filled: Vec<usize> = (0..level.len())
        .map(|i| {
            if let Some(n) = level[i] {
                above = n;
                return n;
            }
            let next = level[i..].iter().flatten().next().copied().unwrap_or(below);
            above.max(next)
        })
        .collect();
    let caret = view.selection.first().b;
    let here = rows.iter().position(|r| r.range.contains(&caret) || r.range.end == caret);
    let normal = s.global("guide").unwrap_or(s.foreground().fade(0.12));
    let active = s.global("active_guide").unwrap_or(s.foreground().fade(0.3));
    let active_level = here.map(|i| filled[i].div_ceil(tab)).filter(|l| *l > 0).map(|l| l - 1);
    // Rows of the block the caret is in.
    let block = here.zip(active_level).map(|(i, l)| {
        let deep = |k: &usize| filled[*k].div_ceil(tab) > l;
        let a = (0..=i).rev().take_while(deep).last().unwrap_or(i);
        let b = (i..rows.len()).take_while(deep).last().unwrap_or(i);
        (a..=b, l)
    });
    let width = 1.0 / p.scale.min(2.0);
    for (i, row) in rows.iter().enumerate() {
        for k in 0..filled[i].div_ceil(tab) {
            let is_active =
                has("draw_active") && block.as_ref().is_some_and(|(r, l)| r.contains(&i) && *l == k);
            if is_active || has("draw_normal") {
                let gx = x + (k * tab) as f32 * em;
                p.rect(Rect::new(gx, row.y, width, h), if is_active { active } else { normal });
            }
        }
    }
}

fn rulers(p: &mut Painter, app: &App, v: ViewId, s: &ColorScheme, x: f32, r: Rect, em: f32) {
    let list = app.view(v).settings.get("rulers");
    for ruler in list.map_or(&[][..], Value::items) {
        // Either a column or `[column, color or style]`.
        let column = ruler.as_f64().or_else(|| ruler.items().first()?.as_f64());
        if let Some(c) = column {
            let color = s.global("rulers").unwrap_or(s.foreground().fade(0.12));
            p.rect(Rect::new(x + c as f32 * em, r.y, 1.0 / p.scale.min(2.0), r.h), color);
        }
    }
}

/// Regions of commands and plugins, first the filled ones below the text and
/// then the lines on top of it.
#[allow(clippy::too_many_arguments)]
fn regions(
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    x: f32,
    h: f32,
    em: f32,
    lines: bool,
) {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return };
    let visible = first.range.start..=last.range.end;
    for (name, set) in &app.view(v).regions {
        if set.flags & rf::HIDDEN != 0 || (set.scope.is_empty() && name != "find") {
            continue;
        }
        let under = set.flags
            & (rf::DRAW_SOLID_UNDERLINE | rf::DRAW_STIPPLED_UNDERLINE | rf::DRAW_SQUIGGLY_UNDERLINE);
        let unseen = rf::DRAW_NO_FILL | rf::DRAW_NO_OUTLINE;
        if under == 0 && set.flags & unseen == unseen {
            continue;
        }
        let color = scope_color(s, &set.scope);
        for r in set.regions.iter().filter(|r| r.end() >= *visible.start() && r.begin() <= *visible.end()) {
            if r.is_empty() {
                if lines && set.flags & rf::DRAW_EMPTY != 0 {
                    for row in rows.iter().filter(|row| row.range.contains(&r.b) || row.range.end == r.b) {
                        let cx = x + row.layout.locate(r.b).1;
                        p.rect(Rect::new(cx, row.y, 1.0, h), color);
                    }
                }
                continue;
            }
            if under != 0 {
                for (i, x0, x1) in extents(rows, r, 0.0).filter(|_| lines) {
                    let (y, wide) = (rows[i].y + h - 2.5, x1 - x0);
                    if under & rf::DRAW_SQUIGGLY_UNDERLINE != 0 {
                        p.squiggle(x + x0, y, wide, color);
                    } else if under & rf::DRAW_STIPPLED_UNDERLINE != 0 {
                        p.dots(Rect::new(x + x0, y, wide, 1.0), color);
                    } else {
                        p.rect(Rect::new(x + x0, y, wide, 1.0), color);
                    }
                }
            }
            let fill = (set.flags & rf::DRAW_NO_FILL == 0).then(|| color.fade(0.35));
            let line = (set.flags & rf::DRAW_NO_OUTLINE == 0).then_some(color);
            match lines {
                false if fill.is_some() => blob(p, rows, r, x, h, em, fill, None, 2.0),
                true if line.is_some() => blob(p, rows, r, x, h, em, None, line, 2.0),
                _ => {}
            }
        }
    }
}

/// The color of a scope, or of names like `region.redish`.
pub fn scope_color(s: &ColorScheme, scope: &str) -> Color {
    if let Some(name) = scope.strip_prefix("region.") {
        let var = format!("--{}", name.split(['.', ' ']).next().unwrap_or(name));
        if let Some(c) = s.vars().get(&var).and_then(|t| Color::eval(t, s.vars())) {
            return c;
        }
    }
    s.style(remex_syntax::ScopeStack::parse(scope)).fg
}

#[allow(clippy::too_many_arguments)]
fn matches(
    p: &mut Painter,
    app: &App,
    w: WindowId,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    x: f32,
    h: f32,
    em: f32,
    rope: &Rope,
) {
    let found = remex_editor::cmd_find::visible_matches(app, w, v);
    let color = s.global("find_highlight").or(s.global("highlight")).unwrap_or(s.foreground());
    let selection = &app.view(v).selection;
    for r in &found {
        let region = Region::new(r.start, r.end);
        if !selection.contains(&region) {
            blob(p, rows, &region, x, h, em, Some(color.fade(0.22)), Some(color.fade(0.9)), 2.0);
        }
    }
    // Other places with the selected text.
    let first = selection.first();
    let simple = selection.len() < 50 && !first.is_empty() && first.len() < 200;
    if found.is_empty() && simple && app.view(v).settings.bool("match_selection", true) {
        let text = rope.text(first.range());
        if text.trim().is_empty() || text.contains('\n') {
            return;
        }
        let Ok(f) = Finder::new(&text, FindFlags { regex: false, case: true, word: false }) else { return };
        let (Some(a), Some(b)) = (rows.first(), rows.last()) else { return };
        for r in f.all(rope, a.range.start..b.range.end.min(a.range.start + (1 << 20)), 1000) {
            let region = Region::new(r.start, r.end);
            if !selection.iter().any(|s| s.begin() < r.end && r.start < s.end()) {
                blob(p, rows, &region, x, h, em, None, Some(s.foreground().fade(0.45)), 2.0);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn selection(
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    x: f32,
    h: f32,
    em: f32,
    focused: bool,
) {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return };
    let color = s.global("selection").unwrap_or(s.foreground().fade(0.2));
    let color = if focused { color } else { s.global("inactive_selection").unwrap_or(color.fade(0.6)) };
    let line = s.global("selection_border").filter(|_| focused);
    let radius = s.option("selection_corner_radius").and_then(|r| r.parse().ok()).unwrap_or(2.0);
    let regions = &app.view(v).selection;
    let from = regions.partition_point(|r| r.end() < first.range.start);
    for r in regions[from..].iter().take_while(|r| r.begin() <= last.range.end).filter(|r| !r.is_empty()) {
        blob(p, rows, r, x, h, em, Some(color), line, radius);
    }
}

#[allow(clippy::too_many_arguments)]
fn glyphs(
    p: &mut Painter,
    highlighter: &mut Highlighter,
    s: &ColorScheme,
    rows: &[Row],
    rope: &Rope,
    fonts: &Fonts,
    x: f32,
    h: f32,
    own: Vec<(Range<usize>, Rc<Style>)>,
) {
    let clip = p.clip();
    let m = p.backend.metrics(fonts.variants[0]);
    let rise = (h + m.ascent - m.descent) / 2.0;
    let fold = s.global("fold_marker").unwrap_or(s.foreground());
    let dim = s.global("invisibles").unwrap_or(s.foreground().fade(0.4));
    let mut colors = Colors::new(highlighter, s, rope);
    colors.own = own;
    for row in rows {
        let sub = if row.layout.giant.is_some() { 0 } else { row.sub };
        let glyphs = row.layout.row_glyphs(sub);
        let from = glyphs.partition_point(|g| x + g.x + g.width < clip.x);
        let glyphs = &glyphs[from..];
        let to = glyphs.partition_point(|g| x + g.x <= clip.right());
        let glyphs = &glyphs[..to];
        let (Some(a), Some(b)) = (glyphs.first(), glyphs.last()) else { continue };
        // Folded text in between is not needed.
        let folded = glyphs.iter().any(|g| g.kind == GlyphKind::Fold);
        let base = a.at;
        let text = if folded { String::new() } else { rope.text_lossless(base..b.at + b.len) };
        let baseline = row.y + rise;
        let mut i = 0;
        while i < glyphs.len() {
            let g = &glyphs[i];
            i += 1;
            let gx = x + g.x;
            match g.kind {
                GlyphKind::Text => {
                    let style = colors.at(g.at).clone();
                    let own;
                    let mut cluster = if folded {
                        own = rope.text_lossless(g.at..g.at + g.len);
                        &own[..]
                    } else {
                        &text[g.at - base..g.at - base + g.len]
                    };
                    if let Some(c) = style.bg {
                        p.rect(Rect::new(gx, row.y, g.width, h), c);
                    }
                    let mut width = g.width;
                    // Fonts may have joined shapes for operators like `=>`.
                    if fonts.ligatures && !folded && is_operator(cluster) {
                        let end = glyphs[i..].iter().take(3).take_while(|n| {
                            n.kind == GlyphKind::Text && is_operator(&text[n.at - base..n.at - base + n.len])
                        });
                        let n = end.count();
                        if n > 0 && Rc::ptr_eq(colors.at(glyphs[i + n - 1].at), &style) {
                            let last = &glyphs[i + n - 1];
                            cluster = &text[g.at - base..last.at - base + last.len];
                            width = last.x + last.width - g.x;
                            i += n;
                        }
                    }
                    if cluster != " " {
                        p.glyph(fonts.of(&style), cluster, gx, baseline, style.fg);
                    }
                    if style.underline {
                        p.rect(Rect::new(gx, baseline + 2.0, width, 1.0), style.fg);
                    } else if style.stippled {
                        p.dots(Rect::new(gx, baseline + 2.0, width, 1.0), style.fg);
                    } else if style.squiggly {
                        p.squiggle(gx, baseline + 1.5, width, style.fg);
                    }
                }
                GlyphKind::Fold => {
                    let r = Rect::new(gx + 2.0, row.y + 2.0, g.width - 4.0, h - 4.0);
                    p.rounded(r, fold.fade(0.25), 3.0);
                    for k in 0..3 {
                        let dot = r.center(3.0 * 3.0 + 4.0, 2.0);
                        p.rounded(Rect::new(dot.x + k as f32 * 5.0, dot.y, 2.0, 2.0), fold, 1.0);
                    }
                }
                GlyphKind::Control => {
                    let b = rope.byte_at(g.at).unwrap_or(0);
                    p.outline(Rect::new(gx + 1.0, row.y + 2.0, g.width - 2.0, h - 4.0), dim, 2.0, 1.0);
                    let label = format!("{b:#04x}");
                    let font = fonts.variants[0];
                    let wide = p.text_width(font, &label);
                    p.text(font, &label, gx + (g.width - wide) / 2.0, baseline, dim);
                }
                GlyphKind::Tab | GlyphKind::Phantom(_) => {}
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn misspellings(
    p: &mut Painter,
    app: &mut App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    fonts: &Fonts,
    x: f32,
    h: f32,
    em: f32,
) {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else { return };
    let (view, b) = app.both(v);
    let parts = view.shown_parts(first.layout.range.start..last.layout.range.end);
    let lines = |p: Range<usize>| b.rope.byte_to_line(p.start)..=b.rope.byte_to_line(p.end);
    // The next part does not begin right behind this one.
    let lines: Vec<_> =
        parts.into_iter().map(|p| p.start..p.end.max(p.start + 1) - 1).flat_map(lines).collect();
    let words = spell::in_lines(app, v, lines);
    let m = p.backend.metrics(fonts.variants[0]);
    let y = (h + m.ascent - m.descent) / 2.0 + 1.5;
    let color = s.global("misspelling").unwrap_or(Color::from_rgba8([0xe0, 0x40, 0x40, 255]));
    for word in words {
        for (i, x0, x1) in extents(rows, &Region::new(word.start, word.end), em) {
            p.squiggle(x + x0, rows[i].y + y, x1 - x0, color);
        }
    }
}

fn is_operator(cluster: &str) -> bool {
    matches!(
        cluster,
        "-" | "="
            | "<"
            | ">"
            | "!"
            | "&"
            | "|"
            | ":"
            | "+"
            | "*"
            | "/"
            | "."
            | "~"
            | "#"
            | "?"
            | "$"
            | "%"
            | "^"
            | "@"
    )
}

#[allow(clippy::too_many_arguments)]
fn white_space(
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    rope: &Rope,
    x: f32,
    h: f32,
    em: f32,
) {
    let view = app.view(v);
    let modes = match view.settings.get("draw_white_space") {
        Some(Value::Str(s)) => vec![s.clone()],
        Some(v) => v.items().iter().filter_map(|m| Some(m.as_str()?.to_owned())).collect(),
        None => return,
    };
    let all = modes.iter().any(|m| m == "all");
    if !all && !(modes.iter().any(|m| m == "selection") && view.selection.has_text()) {
        return;
    }
    let color = s.global("invisibles").unwrap_or(s.foreground().fade(0.35));
    let mut n = 0;
    for row in rows {
        let sub = if row.layout.giant.is_some() { 0 } else { row.sub };
        for g in row.layout.row_glyphs(sub) {
            let b = rope.byte_at(g.at);
            if !matches!(b, Some(b' ' | b'\t')) || g.len == 0 || g.width == 0.0 || n > 20_000 {
                continue;
            }
            if !all {
                let i = view.selection.partition_point(|r| r.end() <= g.at);
                if view.selection.get(i).is_none_or(|r| r.begin() > g.at) {
                    continue;
                }
            }
            n += 1;
            let (gx, mid) = (x + g.x, row.y + h / 2.0);
            if b == Some(b' ') {
                p.rounded(Rect::new(gx + em / 2.0 - 0.75, mid - 0.75, 1.5, 1.5), color, 0.75);
            } else {
                let end = gx + g.width - 3.0;
                p.line((gx + 2.0, mid), (end, mid), 0.75, color);
                p.line((end - 2.5, mid - 2.5), (end, mid), 0.75, color);
                p.line((end - 2.5, mid + 2.5), (end, mid), 0.75, color);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn brackets(
    ui: &mut Ui,
    p: &mut Painter,
    app: &mut App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    x: f32,
    h: f32,
) {
    let view = app.view(v);
    if view.selection.len() != 1
        || !view.selection.first().is_empty()
        || !view.settings.bool("match_brackets", true)
    {
        return;
    }
    let at = view.selection.first().b;
    let count = app.buffer(v).change_count;
    let cache = ui.views.entry(v).or_default();
    let pair = match cache.brackets {
        Some((c, a, pair)) if c == count && a == at => pair,
        _ => {
            // A pair that is far away appears some frames later.
            let mut search = std::mem::take(&mut cache.bracket_search);
            let found = search.find(app, v, at, Duration::from_millis(2));
            let cache = ui.views.entry(v).or_default();
            cache.bracket_search = search;
            match found {
                Some(pair) => cache.brackets = Some((count, at, pair)),
                None => ui.wake_in(Duration::from_millis(16)),
            }
            found.flatten()
        }
    };
    let Some((a, b)) = pair else { return };
    let touches = |c: usize| at == c || at == c + 1;
    let prefix = if touches(a) || touches(b) { "brackets" } else { "bracket_contents" };
    let color = s.global(&format!("{prefix}_foreground")).unwrap_or(s.foreground());
    let options = s.option(&format!("{prefix}_options")).unwrap_or("underline");
    for at in [a, b] {
        for (i, x0, x1) in extents(rows, &Region::new(at, at + 1), 0.0) {
            let y = rows[i].y;
            if options.contains("squiggly") {
                p.squiggle(x + x0, y + h - 3.0, x1 - x0, color);
            } else if options.contains("stippled") {
                p.dots(Rect::new(x + x0, y + h - 2.0, x1 - x0, 1.0), color);
            } else if options.contains("underline") {
                p.rect(Rect::new(x + x0, y + h - 2.0, x1 - x0, 1.0), color);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn carets(
    ui: &mut Ui,
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    x: f32,
    top: f32,
    h: f32,
    em: f32,
    focused: bool,
) {
    let view = app.view(v);
    if !focused || !ui.key {
        return;
    }
    let get = |k: &str, d: f64| view.settings.float(k, d) as f32;
    let color = s.global("caret").unwrap_or(s.foreground());
    let begin = p.scene.instances.len();
    let (up, down, wide) =
        (get("caret_extra_top", 0.0), get("caret_extra_bottom", 0.0), get("caret_extra_width", 0.0));
    let block = view.settings.bool("block_caret", false) || view.overwrite;
    let rope = &app.buffer(v).rope;
    let visible = view.visible_range(rope);
    let clip = p.clip();
    let from = view.selection.partition_point(|r| r.b < visible.start);
    for r in view.selection[from..].iter().take_while(|r| r.b <= visible.end) {
        let (row, cx) = view.locate(rope, r.b);
        let y = top + (view.row_top(row) - view.shown_y) as f32;
        if y > clip.bottom() || y + h < clip.y {
            continue;
        }
        if block {
            let c = s.global("block_caret").unwrap_or(color.fade(0.5));
            p.rect(Rect::new(x + cx, y, em, h), c);
        } else {
            p.rect(Rect::new(x + cx - 0.5, y - up + 1.0, 1.0 + wide, h + up + down - 2.0), color);
        }
    }
    let shapes = begin..p.scene.instances.len();
    ui.carets = Some(Carets {
        opacity: p.scene.instances[shapes.clone()].iter().map(|i| i.color[3]).collect(),
        style: view.settings.str("caret_style").unwrap_or("smooth").to_owned(),
        shapes,
    });
}

fn annotations(p: &mut Painter, app: &App, v: ViewId, s: &ColorScheme, rows: &[Row], text: Rect, h: f32) {
    let font = p.backend.font(&FontSpec { family: String::new(), size: 11.0, bold: false, italic: false });
    // Where the next one of each row ends.
    let mut ends = vec![text.right() - 8.0; rows.len()];
    for set in app.view(v).regions.values().filter(|s| !s.annotations.is_empty()) {
        let color = scope_color(s, &set.scope);
        for (r, note) in set.regions.iter().zip(&set.annotations) {
            let here = |row: &Row| row.layout.range.start <= r.b && r.b <= row.layout.range.end;
            let Some(i) = rows.iter().position(here) else { continue };
            let row = &rows[i];
            let w = p.text_width(font, note) + 14.0;
            let left = (ends[i] - w).max(text.x + row.end_x + 12.0);
            ends[i] = left - 4.0;
            let r = Rect::new(left, row.y + 1.0, w, h - 2.0);
            p.rounded(r, color.with_alpha(0.18), 3.0);
            p.label(font, note, r.inset([7.0, 0.0, 0.0, 0.0]), color);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_gutter(
    ui: &mut Ui,
    p: &mut Painter,
    app: &mut App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    rope: &Rope,
    fonts: &Fonts,
    r: Rect,
    h: f32,
    em: f32,
) {
    if let Some(c) = s.global("gutter") {
        p.rect(r, c);
    }
    ui.hit(r, Target::Gutter(v));
    let settings = app.view(v).settings.clone();
    let numbers = settings.bool("line_numbers", true);
    let relative = settings.bool("relative_line_numbers", false);
    let folds = settings.bool("fold_buttons", true);
    let plain = s.global("gutter_foreground").unwrap_or(s.foreground().fade(0.4));
    let strong =
        s.global("gutter_foreground_highlight").or(s.global("line_highlight_foreground")).unwrap_or(plain);
    let m = p.backend.metrics(fonts.variants[0]);
    let rise = (h + m.ascent - m.descent) / 2.0;
    let edge = r.right() - 6.0 - if folds { 14.0 } else { 0.0 };
    let carets: Vec<usize> =
        app.view(v).selection.iter().take(1000).map(|c| rope.byte_to_line(c.b)).collect();
    let here = carets.first().copied().unwrap_or(0);
    let tab = app.view(v).options.tab_size;
    let hovered = p.hovered(r);
    p.clipped(r, |p| {
        for row in rows.iter().filter(|r| r.sub == 0) {
            if app.view(v).is_below_hidden(row.range.start) {
                p.rect(Rect::new(r.x, row.y - 0.5, r.w, 1.0), plain);
            }
            if numbers {
                let n = if relative && row.line != here { row.line.abs_diff(here) } else { row.line + 1 };
                let text = n.to_string();
                let on = carets.binary_search(&row.line).is_ok();
                let x = edge - text.len() as f32 * em;
                p.text(fonts.variants[0], &text, x, row.y + rise, if on { strong } else { plain });
            }
            let start = row.layout.range.start;
            let folded =
                app.view(v).folds().iter().any(|f| f.start >= start && f.start <= rope.line_end(start));
            if folds
                && (folded || hovered)
                && (folded || remex_editor::cmd_fold::is_foldable(rope, start, tab))
            {
                let b = Rect::new(edge + 1.0, row.y, 14.0, h);
                let a = Attrs::default().with(Attrs::EXPANDED, !folded).with(Attrs::HOVER, p.hovered(b));
                let own = p.props("fold_button_control", a);
                if own.layers.iter().any(|l| l.texture.is_some()) {
                    p.leaf("fold_button_control", a, row.line as u64, b);
                } else {
                    let draw = if folded { paint::chevron_right } else { paint::chevron_down };
                    draw(p, b, if p.hovered(b) { strong } else { plain });
                }
                ui.hit(b.intersect(&p.clip()), Target::Fold(v, start));
            }
        }
        icons(p, app, v, s, rows, r, h);
        if cmd_diff::is_on(app, v) {
            diff_marks(ui, p, app, v, s, rows, r, h);
        }
    });
}

/// Bookmarks and other icons that regions have.
fn icons(p: &mut Painter, app: &App, v: ViewId, s: &ColorScheme, rows: &[Row], r: Rect, h: f32) {
    for (name, set) in &app.view(v).regions {
        if set.icon.is_empty() && name != "bookmarks" {
            continue;
        }
        for region in &set.regions {
            let at = region.begin();
            let row = rows
                .iter()
                .find(|row| row.sub == 0 && row.layout.range.start <= at && at <= row.layout.range.end);
            let Some(row) = row else { continue };
            let place = Rect::new(r.x + 2.0, row.y, 14.0, h);
            let color =
                if set.scope.is_empty() { s.foreground().fade(0.7) } else { scope_color(s, &set.scope) };
            match set.icon.as_str() {
                "circle" => p.outline(place.center(8.0, 8.0), color, 4.0, 1.5),
                "dot" => p.rounded(place.center(8.0, 8.0), color, 4.0),
                "" | "bookmark" => {
                    let b = place.center(7.0, 9.0);
                    p.line((b.x, b.y), (b.right(), b.y + b.h / 2.0), 1.5, color);
                    p.line((b.right(), b.y + b.h / 2.0), (b.x, b.bottom()), 1.5, color);
                }
                path => {
                    let path = if path.contains('/') {
                        path.to_owned()
                    } else {
                        format!("Theme - Default/{path}.png")
                    };
                    p.image(&path, place, if set.scope.is_empty() { Color::WHITE } else { color });
                }
            }
        }
    }
}

fn diff_color(s: &ColorScheme, key: &str, default: u32) -> Color {
    let [_, r, g, b] = default.to_be_bytes();
    s.global(key).unwrap_or(Color::from_rgba8([r, g, b, 255]))
}

fn diff_width(s: &ColorScheme) -> f32 {
    s.option("line_diff_width").and_then(|w| w.parse().ok()).unwrap_or(2.0)
}

/// The visible rows with text from before changes, and which change they are of.
fn old_rows(app: &App, v: ViewId, r: Rect) -> Vec<(usize, Row)> {
    let view = app.view(v);
    let h = view.line_height();
    let mut out = Vec::new();
    for (i, c) in view.changes().iter().enumerate() {
        let Some(top) = view.change_top(c) else { continue };
        let mut y = r.y + (top - view.shown_y) as f32;
        for layout in &c.lines {
            for sub in 0..layout.rows.len() {
                if y + h > r.y && y < r.bottom() {
                    let last = layout.row_glyphs(sub).last();
                    let ends = sub + 1 == layout.rows.len();
                    out.push((
                        i,
                        Row {
                            y,
                            row: 0,
                            line: layout.line,
                            sub,
                            range: layout.rows[sub].at
                                ..layout.rows.get(sub + 1).map_or(layout.range.end, |r| r.at),
                            end_x: last.map_or(0.0, |g| g.x + g.width),
                            ends,
                            layout: layout.clone(),
                        },
                    ));
                }
                y += h;
            }
        }
    }
    out
}

/// Colors lines and words that changed, where old lines are shown.
#[allow(clippy::too_many_arguments)]
fn change_colors(
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    old: &[(usize, Row)],
    r: Rect,
    x: f32,
    h: f32,
    em: f32,
) {
    let changes = app.view(v).changes();
    if changes.is_empty() {
        return;
    }
    let color = |scope: &str, key: &str, default: u32, share: f32| {
        let own = s.style(remex_syntax::ScopeStack::parse(scope)).bg;
        own.unwrap_or_else(|| diff_color(s, key, default).fade(share))
    };
    let deleted = ["diff.deleted", "diff.deleted.char"];
    let deleted =
        [0.14, 0.32].map(|n| color(deleted[usize::from(n > 0.2)], "line_diff_deleted", 0xe0_60_60, n));
    let inserted = ["diff.inserted", "diff.inserted.char"];
    let inserted =
        [0.14, 0.32].map(|n| color(inserted[usize::from(n > 0.2)], "line_diff_added", 0x70_b0_60, n));
    let mut paint = |row: &Row, parts: &[Range<usize>], colors: [Color; 2]| {
        p.rect(Rect::new(r.x, row.y, r.w, h), colors[0]);
        let from = parts.partition_point(|part| part.end <= row.range.start);
        for part in parts[from..].iter().take_while(|part| part.start < row.range.end) {
            if let Some((a, b)) = row.extent(part.start, part.end.min(row.range.end), em) {
                p.rounded(Rect::new(x + a, row.y, b - a, h), colors[1], 2.0);
            }
        }
    };
    for (i, row) in old {
        paint(row, &changes[*i].parts.0, deleted);
    }
    for row in rows {
        let i = changes.partition_point(|c| c.hunk.new.end <= row.line);
        if let Some(c) = changes.get(i).filter(|c| c.hunk.new.contains(&row.line)) {
            paint(row, &c.parts.1, inserted);
        }
    }
}

/// The lines from before the changes that are shown.
#[allow(clippy::too_many_arguments)]
fn old_text(
    ui: &mut Ui,
    p: &mut Painter,
    app: &mut App,
    v: ViewId,
    s: &ColorScheme,
    old: &[(usize, Row)],
    fonts: &Fonts,
    x: f32,
    h: f32,
) {
    let Some((i, last)) = old.last() else { return };
    let (rope, last) = (app.view(v).changes()[*i].old.clone(), last.line);
    let Some(highlighter) = cmd_diff::highlighter(app, v) else { return };
    // Everything above has to be parsed first, a little in every frame.
    if !highlighter.advance(&rope, last, Duration::from_millis(3)) {
        ui.moving = true;
    }
    for (_, row) in old {
        glyphs(p, highlighter, s, std::slice::from_ref(row), &rope, fonts, x, h, vec![]);
    }
}

#[allow(clippy::too_many_arguments)]
fn diff_marks(
    ui: &mut Ui,
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    rows: &[Row],
    r: Rect,
    h: f32,
) {
    let b = app.buffer(v);
    let count = (b.change_count, b.reference().count);
    let cache = ui.views.entry(v).or_default();
    let hunks = match &cache.hunks {
        Some((c, h)) if *c == count => h.clone(),
        old => {
            // A long comparison waits for a pause while typing fast.
            let old = old.clone();
            let quick = cmd_diff::quick_hunks(app, v);
            if quick.is_none() && app.caret_moved.elapsed() < Duration::from_millis(60) && old.is_some() {
                ui.wake_in(Duration::from_millis(80));
                old.expect("just checked").1
            } else {
                let h = Rc::new(quick.unwrap_or_else(|| cmd_diff::hunks(app, v)));
                ui.views.entry(v).or_default().hunks = Some((count, h.clone()));
                h
            }
        }
    };
    if hunks.is_empty() {
        return;
    }
    let get = |k: &str, d: u32| diff_color(s, k, d);
    let width = diff_width(s);
    let x = r.right() - width - 2.0;
    for row in rows {
        let i = hunks.partition_point(|h| h.new.end < row.line);
        for hunk in hunks[i..].iter().take(2) {
            if hunk.new.is_empty() {
                if hunk.new.start == row.line && row.sub == 0 {
                    p.rect(
                        Rect::new(x - 2.0, row.y - 1.0, width + 4.0, 2.0),
                        get("line_diff_deleted", 0xe0_60_60),
                    );
                }
            } else if hunk.new.contains(&row.line) {
                let color = match hunk.old.is_empty() {
                    true => get("line_diff_added", 0x70_b0_60),
                    false => get("line_diff_modified", 0xd0_b0_50),
                };
                p.rect(Rect::new(x, row.y, width, h), color);
            }
        }
    }
}

const MINI_ROW: f32 = 2.0;
const MINI_COLUMN: f32 = 1.0;

/// How the minimap is scrolled: its first row, and the part of the document
/// that the view shows as a range of `y`.
pub fn minimap_scroll(app: &App, v: ViewId, height: f32) -> (f64, f64, f64) {
    let view = app.view(v);
    // Rows are the same in both, but phantoms are only in the text.
    let mini = |y: f64| view.row_at(y) * f64::from(MINI_ROW);
    let content = view.row_count() as f64 * f64::from(MINI_ROW);
    let shown = mini(view.shown_y + f64::from(view.size.1)) - mini(view.shown_y);
    let room = (content + shown.min(f64::from(height)) * 0.0 - f64::from(height)).max(0.0);
    let max = view.max_scroll();
    let top = if max > 0.0 { room * (view.shown_y / max).clamp(0.0, 1.0) } else { 0.0 };
    (top, mini(view.shown_y) - top, shown)
}

#[allow(clippy::too_many_arguments)]
fn draw_minimap(
    ui: &mut Ui,
    p: &mut Painter,
    app: &mut App,
    v: ViewId,
    s: &Rc<ColorScheme>,
    rope: &Rope,
    r: Rect,
) {
    ui.hit(r, Target::Minimap(v));
    let (top, view_y, view_h) = minimap_scroll(app, v, r.h);
    let first = (top / f64::from(MINI_ROW)) as usize;
    let end = (first + (r.h / MINI_ROW) as usize + 2).min(app.view(v).row_count());
    let mut map = std::mem::take(&mut ui.views.entry(v).or_default().minimap);
    if !map.scheme.as_ref().is_some_and(|old| Rc::ptr_eq(old, s)) {
        map = Minimap { scheme: Some(s.clone()), ..Minimap::default() };
    }
    let begin = Instant::now();
    // Blocks to draw, with their first row.
    let mut shown: Vec<((u64, usize), usize)> = Vec::new();
    for part in minimap_parts(app, v, first..end) {
        let view = app.view(v);
        let (look, from) = (view.look(), view.first_row(part.first));
        let rows = match part.first + part.lines {
            next if next < rope.line_count() => view.first_row(next) - from,
            _ => view.row_count() - from,
        };
        let key = (part.stamp, look, rows);
        let blocks = first.saturating_sub(from) / BLOCK..rows.min(end.saturating_sub(from)).div_ceil(BLOCK);
        for i in blocks {
            let (id, row) = ((part.id, i), from + i * BLOCK);
            shown.push((id, row));
            // An old picture is better than one without colors.
            let good = (map.blocks.get(&id)).is_some_and(|b| {
                if part.known { b.colored && b.key == key } else { b.colored || b.key == key }
            });
            if good {
                continue;
            }
            if begin.elapsed() > Duration::from_micros(1500) {
                ui.moving = true;
                continue;
            }
            let count = BLOCK.min(rows - i * BLOCK);
            let bars = minimap_bars(app, v, s, rope, row, count, r.w / MINI_COLUMN);
            map.blocks.insert(id, Block { key, colored: part.known, bars });
        }
    }
    let wanted: HashSet<_> = shown.iter().map(|s| s.0).collect();
    map.blocks.retain(|id, _| wanted.contains(id));
    p.clipped(r, |p| {
        let hover = p.hovered(r) || ui.drags_minimap(v);
        let props = p.props("minimap_control", Attrs::default().with(Attrs::HOVER, hover));
        let y0 = f64::from(r.y) - top;
        let one = 1.0 / p.scale.min(2.0);
        let bars = shown.iter().filter_map(|(id, row)| Some((row, &map.blocks.get(id)?.bars)));
        for (first, Bar(row, x, w, color)) in bars.flat_map(|(row, b)| b.iter().map(move |b| (*row, b))) {
            let y = (y0 + (first + *row as usize) as f64 * f64::from(MINI_ROW)) as f32;
            p.rect(Rect::new(r.x + x * MINI_COLUMN + 2.0, y, w * MINI_COLUMN, MINI_ROW - one), *color);
        }
        let always = app.view(v).settings.bool("always_show_minimap_viewport", false);
        let opacity = props.tween("viewport_opacity").map_or(if hover { 0.35 } else { 0.0 }, |t| t.target);
        let opacity = if always { opacity.max(0.25) } else { opacity };
        let color = props.color("viewport_color").unwrap_or(s.foreground().fade(0.4));
        p.rect(Rect::new(r.x, r.y + view_y as f32, r.w, view_h as f32), color.fade(opacity));
    });
    ui.views.entry(v).or_default().minimap = map;
}

/// The parts of the text with some rows.
fn minimap_parts(app: &mut App, v: ViewId, rows: Range<usize>) -> Vec<Part> {
    if rows.is_empty() {
        return vec![];
    }
    let view = app.view(v);
    let (first, last) = (view.line_at_row(rows.start).0, view.line_at_row(rows.end - 1).0);
    app.buffer_mut(v).highlighter.parts(first..last + 1)
}

fn minimap_bars(
    app: &mut App,
    v: ViewId,
    s: &ColorScheme,
    rope: &Rope,
    first: usize,
    count: usize,
    columns: f32,
) -> Vec<Bar> {
    let mut out = Vec::new();
    let em = app.view(v).measure().em();
    let rows: Vec<_> = (first..(first + count).min(app.view(v).row_count()))
        .map(|row| {
            let view = app.view(v);
            let (line, sub) = view.line_at_row(row);
            view.layout(rope, line, sub)
        })
        .collect();
    let mut colors = Colors::new(&mut app.buffer_mut(v).highlighter, s, rope);
    for (row, (layout, sub)) in rows.iter().enumerate() {
        let mut bar: Option<Bar> = None;
        for g in layout.row_glyphs(*sub) {
            let x = g.x / em;
            if x > columns {
                break;
            }
            let blank =
                g.len == 0 || g.kind == GlyphKind::Tab || (g.len == 1 && rope.byte_at(g.at) == Some(b' '));
            if blank {
                out.extend(bar.take());
                continue;
            }
            let color = colors.at(g.at).fg.fade(0.55);
            match &mut bar {
                Some(b) if b.3 == color => b.2 = x + g.width / em - b.1,
                _ => {
                    out.extend(bar.take());
                    bar = Some(Bar(row as u32, x, g.width / em, color));
                }
            }
        }
        out.extend(bar.take());
    }
    out
}

pub fn scroll_bars(
    ui: &mut Ui,
    p: &mut Painter,
    app: &App,
    v: ViewId,
    s: &ColorScheme,
    r: Rect,
    minimap: f32,
) {
    let view = app.view(v);
    if view.is_widget()
        && view.element.as_deref().is_some_and(|e| !e.starts_with("output.") && e != "console")
    {
        return;
    }
    let max = view.max_scroll();
    let dark = s.is_dark();
    if max > 0.0 {
        let track = Rect::new(r.right() - 9.0, r.y, 9.0, r.h);
        let total = max + f64::from(view.size.1);
        let size = ((f64::from(r.h) / total) as f32 * r.h).max(28.0).min(r.h);
        let at = (view.shown_y / max) as f32 * (r.h - size);
        let thumb = Rect::new(track.x, track.y + at, 9.0, size);
        ui.scroll_bar(p, Target::ScrollV(v), track, thumb, dark, view.shown_y as f32);
    }
    let width = view.content_width() + if view.page.is_some() { 0.0 } else { 30.0 };
    if view.content_width() > view.size.0 {
        let left = (r.right() - minimap - view.size.0 - 4.0).max(r.x);
        let track = Rect::new(left, r.bottom() - 9.0, view.size.0, 9.0);
        let room = (width - view.size.0).max(1.0);
        let size = (view.size.0 / width * track.w).max(28.0);
        let at = (view.scroll.0 / room).min(1.0) * (track.w - size);
        let thumb = Rect::new(track.x + at, track.y, size, 9.0);
        ui.scroll_bar(p, Target::ScrollH(v), track, thumb, dark, view.scroll.0);
    }
}
