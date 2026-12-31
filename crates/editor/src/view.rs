//! A view shows a buffer: selection, scrolling, folds and marked regions.

use crate::buffer::{Batch, BufferId};
use crate::cmd_diff::Shown;
use crate::layout::{
    Columns, GIANT, Inline, LayoutOptions, LineLayout, Measure, RowIndex, giant_rows, giant_stride,
};
use crate::page::Page;
use crate::phantom::{Gaps, Phantom, Place};
use crate::region::{Region, Selection};
use remex_config::{Settings, Value};
use remex_text::{Places, Rope};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewId(pub u64);

/// Regions added by commands and plugins under a key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RegionSet {
    pub regions: Vec<Region>,
    pub scope: String,
    pub icon: String,
    pub flags: u32,
    /// Plain text at the end of the lines, one for each region.
    pub annotations: Vec<String>,
    /// How far the ends lay outside the text, if any did. Only plugins that
    /// ask for their regions see that.
    pub over: Vec<(i64, i64)>,
}

pub mod region_flags {
    pub const DRAW_EMPTY: u32 = 1;
    pub const HIDE_ON_MINIMAP: u32 = 2;
    pub const DRAW_EMPTY_AS_OVERWRITE: u32 = 4;
    pub const PERSISTENT: u32 = 16;
    pub const DRAW_NO_FILL: u32 = 32;
    pub const HIDDEN: u32 = 128;
    pub const DRAW_NO_OUTLINE: u32 = 256;
    pub const DRAW_SOLID_UNDERLINE: u32 = 512;
    pub const DRAW_STIPPLED_UNDERLINE: u32 = 1024;
    pub const DRAW_SQUIGGLY_UNDERLINE: u32 = 2048;
    /// The text gets the color of the scope, if the color scheme has one.
    pub const COLOR_TEXT: u32 = 4096;
}

/// Options read from the settings once instead of on every use.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub tab_size: usize,
    pub spaces: bool,
    pub wrap: Wrap,
    pub wrap_width: usize,
    pub indent_wrapped: bool,
    pub separators: String,
    pub sub_separators: String,
    pub scroll_past_end: f32,
    pub smooth_scroll: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wrap {
    Off,
    On,
    /// On for prose, off for source code.
    Auto,
}

impl Options {
    pub fn new(s: &Settings) -> Options {
        let wrap = match s.get("word_wrap") {
            Some(v) if v.as_str() == Some("auto") => Wrap::Auto,
            Some(v) if v.truthy() => Wrap::On,
            _ => Wrap::Off,
        };
        let past = s.get("scroll_past_end");
        Options {
            tab_size: s.int("tab_size", 4).clamp(1, 64) as usize,
            spaces: s.bool("translate_tabs_to_spaces", false),
            wrap,
            wrap_width: s.int("wrap_width", 0).max(0) as usize,
            indent_wrapped: s.bool("indent_subsequent_lines", true),
            separators: s.str("word_separators").unwrap_or("./\\()\"'-:,.;<>~!@#$%^&*|+=[]{}`~?").to_owned(),
            sub_separators: s.str("sub_word_separators").unwrap_or("_").to_owned(),
            scroll_past_end: past.map_or(0.5, |v| match v.as_bool() {
                Some(b) => f32::from(b),
                None => v.as_f64().unwrap_or(0.5) as f32,
            }),
            smooth_scroll: s.bool("animation_enabled", true),
        }
    }
}

/// Longer changes and lines are only shown in part.
const MAX_OLD: usize = 2000;
const MAX_OLD_LINE: usize = 4096;

/// A command, or equal ones in a row, that changed the selection.
pub struct Move {
    pub command: String,
    pub args: Value,
    pub before: Selection,
    pub after: Selection,
    /// The state of the text at that time.
    pub revision: u64,
}

pub struct View {
    pub id: ViewId,
    pub buffer: BufferId,
    pub selection: Selection,
    pub settings: Settings,
    pub options: Options,
    pub regions: BTreeMap<String, RegionSet>,
    pub status: BTreeMap<String, String>,
    pub overwrite: bool,
    /// Size of the text area in pixels.
    pub size: (f32, f32),
    /// Where the text area is in the window.
    pub origin: (f32, f32),
    /// What is scrolled to, in pixels; `y` may move there gradually.
    pub scroll: (f32, f64),
    pub shown_y: f64,
    /// Snippet fields still to be visited, and the current one.
    pub fields: Vec<Vec<Region>>,
    pub field: usize,
    /// Commands that only changed the selection, for soft undo and redo.
    pub moves: Vec<Move>,
    pub undone_moves: Vec<Move>,
    /// Starts of the lines with a caret that were indented by themselves.
    pub made_lines: Vec<usize>,
    /// Names the input or output this view belongs to, such as `find`.
    pub element: Option<String>,
    /// Is the syntax prose, which wraps by default?
    pub prose: bool,
    /// What is shown instead of the text.
    pub page: Option<Page>,
    folds: Vec<Range<usize>>,
    /// Whole lines that are not shown, with their line breaks. A line belongs
    /// to them if its start does. No fold begins in them.
    hidden: Vec<Range<usize>>,
    columns: Option<Columns>,
    /// Sorted by where they begin.
    phantoms: Vec<Phantom>,
    gaps: Gaps,
    /// Changes that are shown with the lines from before.
    changes: Vec<Shown>,
    changes_of: (u64, u64, u64),
    measure: Rc<dyn Measure>,
    rows: RowIndex,
    layouts: RefCell<HashMap<(usize, usize), Rc<LineLayout>>>,
    look: u64,
    laid_out: LayoutOptions,
    widest: std::cell::Cell<f32>,
}

/// Above this size lines are never wrapped, except giant ones.
const MAX_WRAPPED: usize = 64 << 20;

impl View {
    /// Where moves are taken from and put to by undo or redo.
    pub(crate) fn move_lists(&mut self, redo: bool) -> (&mut Vec<Move>, &mut Vec<Move>) {
        let View { moves, undone_moves, .. } = self;
        if redo { (undone_moves, moves) } else { (moves, undone_moves) }
    }

    pub fn new(id: ViewId, buffer: BufferId, settings: Settings, measure: Rc<dyn Measure>) -> View {
        let options = Options::new(&settings);
        let laid_out = LayoutOptions { tab_size: 4, wrap: f32::INFINITY, indent_wrapped: true };
        View {
            id,
            buffer,
            selection: Selection::default(),
            settings,
            options,
            regions: BTreeMap::new(),
            status: BTreeMap::new(),
            overwrite: false,
            size: (800.0, 600.0),
            origin: (0.0, 0.0),
            scroll: (0.0, 0.0),
            shown_y: 0.0,
            fields: vec![],
            field: 0,
            moves: vec![],
            undone_moves: vec![],
            made_lines: Vec::new(),
            element: None,
            prose: false,
            page: None,
            folds: vec![],
            hidden: vec![],
            columns: None,
            phantoms: vec![],
            gaps: Gaps::default(),
            changes: vec![],
            changes_of: (0, 0, 0),
            measure,
            rows: RowIndex::new([(1, 1)]),
            layouts: RefCell::default(),
            look: 0,
            laid_out,
            widest: Default::default(),
        }
    }

    pub fn measure(&self) -> &dyn Measure {
        &*self.measure
    }

    pub fn line_height(&self) -> f32 {
        self.measure.line_height()
    }

    pub fn is_widget(&self) -> bool {
        self.element.is_some()
    }

    fn layout_options(&self, rope: &Rope) -> LayoutOptions {
        let wraps = match self.options.wrap {
            Wrap::Off => false,
            Wrap::On => true,
            Wrap::Auto => self.prose,
        };
        let width = match self.options.wrap_width {
            0 => self.size.0,
            n => n as f32 * self.measure.em(),
        };
        let least = if self.options.wrap_width == 0 { 10.0 } else { 1.0 };
        LayoutOptions {
            tab_size: self.options.tab_size,
            wrap: if wraps && rope.len() <= MAX_WRAPPED {
                width.max(self.measure.em() * least)
            } else {
                f32::INFINITY
            },
            indent_wrapped: self.options.indent_wrapped,
        }
    }

    pub fn wraps(&self) -> bool {
        self.laid_out.wrap.is_finite()
    }

    /// Computes everything that depends on sizes anew, keeping the text at
    /// the top in place.
    pub fn relayout(&mut self, rope: &Rope, measure: Option<Rc<dyn Measure>>) {
        let top = self.top_position(rope);
        if let Some(m) = measure {
            self.measure = m;
        }
        self.laid_out = self.layout_options(rope);
        self.forget_layouts();
        self.widest.set(0.0);
        self.rebuild_rows(rope);
        self.restore_top(rope, top);
    }

    fn forget_layouts(&mut self) {
        self.layouts.borrow_mut().clear();
        self.look += 1;
    }

    /// Another number whenever lines may look different although neither their
    /// text nor its spans have changed.
    pub fn look(&self) -> u64 {
        self.look
    }

    /// To be called when the size or a setting may have changed.
    pub fn update_layout(&mut self, rope: &Rope) {
        if self.layout_options(rope) != self.laid_out {
            self.relayout(rope, None);
        }
        self.clamp_scroll();
    }

    pub fn settings_changed(&mut self, rope: &Rope) {
        self.options = Options::new(&self.settings);
        self.update_layout(rope);
    }

    /// Text position at the top edge and how far it is scrolled past it.
    fn top_position(&self, rope: &Rope) -> (usize, f64) {
        let row = self.row_at(self.scroll.1) as usize;
        if row == 0 {
            return (0, self.scroll.1);
        }
        (self.row_start(rope, row), self.scroll.1 - self.row_top(row))
    }

    fn restore_top(&mut self, rope: &Rope, (at, offset): (usize, f64)) {
        let row = if at == 0 { 0 } else { self.row_of(rope, at) };
        let y = self.row_top(row) + offset;
        self.shown_y += y - self.scroll.1;
        self.scroll.1 = y;
    }

    fn rebuild_rows(&mut self, rope: &Rope) {
        self.count_all_rows(rope);
        self.recount_inline(rope);
        self.arrange(rope);
    }

    fn count_all_rows(&mut self, rope: &Rope) {
        self.count_shown_rows(rope);
        if !self.hidden.is_empty() {
            let places = Places::new(rope);
            let line = |at: usize| places.line(at);
            // The last line may have no line break.
            let end = |at: usize| line(at) + usize::from(at == rope.len() && rope.line_start(at) < at);
            self.rows = self.rows.without(self.hidden.iter().map(|h| line(h.start)..end(h.end)));
        }
    }

    fn count_shown_rows(&mut self, rope: &Rope) {
        let lines = rope.line_count();
        if rope.len() > MAX_WRAPPED {
            // Giant lines are found when they come into view.
            self.rows = RowIndex::new([(lines, 1)]);
            for i in 0..self.folds.len() {
                self.recount_fold(rope, self.folds[i].clone());
            }
            return;
        }
        // Lines that surely fit into one row need no closer look.
        let safe =
            if self.wraps() { (self.laid_out.wrap / (self.measure.em() * 2.2)) as usize } else { GIANT };
        let mut counts: Vec<(usize, usize)> = Vec::new();
        let (mut line, mut len, mut tabs) = (0, 0usize, 0usize);
        let mut pending = Vec::new();
        let tab = self.laid_out.tab_size;
        let mut finish = |line: &mut usize, len: usize, tabs: usize| {
            if len + tabs * tab > safe {
                pending.push(*line);
            }
            *line += 1;
        };
        rope.visit(0..rope.len(), &mut |chunk| {
            let mut from = 0;
            for i in memchr::memchr_iter(b'\n', chunk) {
                len += i - from;
                tabs += count_tabs(&chunk[from..i]);
                finish(&mut line, len, tabs);
                (len, tabs, from) = (0, 0, i + 1);
            }
            len += chunk.len() - from;
            tabs += count_tabs(&chunk[from..]);
            true
        });
        finish(&mut line, len, tabs);
        let mut at = 0;
        for line in pending {
            counts.push((line - at, 1));
            counts.push((1, self.count_rows(rope, line)));
            at = line + 1;
        }
        counts.push((lines - at, 1));
        self.rows = RowIndex::new(counts);
        for i in 0..self.folds.len() {
            self.recount_fold(rope, self.folds[i].clone());
        }
    }

    fn recount_fold(&mut self, rope: &Rope, f: Range<usize>) {
        let (first, last) = (rope.byte_to_line(f.start), rope.byte_to_line(f.end));
        self.rows.splice(first, last - first + 1, &[(1, 1), (last - first, 0)]);
        let n = self.count_rows(rope, first);
        if n != 1 {
            self.rows.splice(first, 1, &[(1, n)]);
        }
    }

    /// Rows of a buffer line in the current layout.
    fn count_rows(&self, rope: &Rope, line: usize) -> usize {
        let range = rope.line_range(line);
        if self.fold_before(range.start).is_some() || self.hidden_at(range.start).is_some() {
            return 0;
        }
        let folded = self.folds.iter().any(|f| f.start <= range.end && f.end >= range.start);
        if !folded && range.len() > GIANT {
            return giant_rows(range.len(), giant_stride(&*self.measure, self.laid_out.wrap));
        }
        if !self.wraps() || (!folded && range.len() < 8 && self.inline(&range).is_empty()) {
            return 1;
        }
        self.build_layout(rope, line).rows.len()
    }

    /// How many lines have how many rows, if nothing wraps, is folded or hidden: one
    /// row each, except for giant lines. Finding each line by its number would take
    /// long in a file that stays on the disk.
    fn count_simple_rows(&self, rope: &Rope, line: usize, lines: usize) -> Vec<(usize, usize)> {
        let (from, to) = (rope.line_to_byte(line), rope.line_to_byte(line + lines));
        if to - from <= GIANT {
            return vec![(lines, 1)];
        }
        // Which of the lines are giant, and how long.
        let mut giants = vec![];
        let (mut n, mut start, mut at) = (0, from, from);
        rope.visit(from..to, &mut |bytes| {
            for i in memchr::memchr_iter(b'\n', bytes) {
                giants.extend(Some((n, at + i - start)).filter(|g| g.1 > GIANT));
                (n, start) = (n + 1, at + i + 1);
            }
            at += bytes.len();
            true
        });
        // The last line of the text has no line break.
        giants.extend(Some((n, to - start)).filter(|g| n < lines && g.1 > GIANT));
        let stride = giant_stride(&*self.measure, self.laid_out.wrap);
        let (mut counts, mut done) = (vec![], 0);
        for (n, len) in giants {
            counts.extend([(n - done, 1), (1, giant_rows(len, stride))]);
            done = n + 1;
        }
        counts.push((lines - done, 1));
        counts.retain(|c| c.0 > 0);
        counts
    }

    /// The fold that hides the start of a line, if any.
    fn fold_before(&self, line_start: usize) -> Option<&Range<usize>> {
        let i = self.folds.partition_point(|f| f.start < line_start);
        self.folds[..i].last().filter(|f| f.end >= line_start)
    }

    /// The line on whose row a line is shown; differs for folded lines.
    pub fn display_line(&self, rope: &Rope, mut line: usize) -> usize {
        loop {
            let start = rope.line_to_byte(line);
            line = rope.byte_to_line(match (self.fold_before(start), self.hidden_at(start)) {
                (Some(f), _) => f.start,
                (_, Some(h)) => h.start.checked_sub(1).unwrap_or(h.end),
                _ => return line,
            });
        }
    }

    /// The hidden lines that the line starting here is one of.
    fn hidden_at(&self, line_start: usize) -> Option<&Range<usize>> {
        self.hidden[..self.hidden.partition_point(|h| h.start <= line_start)]
            .last()
            .filter(|h| line_start < h.end)
    }

    /// Does a line begin right below hidden ones?
    pub fn is_below_hidden(&self, line_start: usize) -> bool {
        self.hidden.binary_search_by_key(&line_start, |h| h.end).is_ok()
    }

    pub fn hidden_lines(&self) -> &[Range<usize>] {
        &self.hidden
    }

    /// Shows all lines but those that the ranges touch. One always stays.
    pub fn hide_lines(&mut self, rope: &Rope, ranges: Vec<Range<usize>>) {
        let next = |at: usize| (rope.line_end(at) + 1).min(rope.len());
        let whole = |r: Range<usize>| {
            let start = rope.line_start(r.start);
            // A range that ends behind a line break does not touch the next line.
            start..if r.end > start && rope.line_start(r.end) == r.end { r.end } else { next(r.end) }
        };
        let mut lines: Vec<Range<usize>> = vec![];
        for mut r in ranges.into_iter().map(whole).filter(|r| !r.is_empty()) {
            // Joined with those it touches. They mostly come in order.
            let from = lines.partition_point(|l| l.end < r.start);
            let to = from + lines[from..].partition_point(|l| l.start <= r.end);
            if from < to {
                r = r.start.min(lines[from].start)..r.end.max(lines[to - 1].end);
            }
            lines.splice(from..to, [r]);
        }
        let all = |r: &Range<usize>| *r == (0..rope.len()) && rope.line_start(r.end) < r.end;
        if lines.first().is_some_and(all) {
            lines[0].start = next(0);
            lines.retain(|r| !r.is_empty());
        }
        self.set_hidden(rope, lines);
    }

    fn set_hidden(&mut self, rope: &Rope, lines: Vec<Range<usize>>) {
        if self.hidden == lines {
            return;
        }
        let top = self.top_position(rope);
        self.hidden = lines;
        let mut folds = std::mem::take(&mut self.folds);
        folds.retain(|f| self.hidden_at(rope.line_start(f.start)).is_none());
        self.folds = folds;
        self.forget_layouts();
        self.rebuild_rows(rope);
        self.restore_top(rope, top);
        self.clamp_scroll();
    }

    /// The nearest position that is not in a hidden line.
    pub fn skip_hidden(&self, rope: &Rope, at: usize, forward: bool) -> usize {
        let Some(h) = self.hidden_at(rope.line_start(at)) else { return at };
        let after = (rope.line_start(h.end) == h.end).then_some(h.end);
        let before = h.start.checked_sub(1);
        if forward { after.or(before) } else { before.or(after) }.unwrap_or(at)
    }

    /// The parts of a range that are not in hidden lines.
    pub fn shown_parts(&self, r: Range<usize>) -> Vec<Range<usize>> {
        let mut parts = Vec::new();
        let mut from = r.start;
        for h in &self.hidden[self.hidden.partition_point(|h| h.end <= r.start)..] {
            if h.start >= r.end {
                break;
            }
            if h.start > from {
                parts.push(from..h.start);
            }
            from = h.end;
        }
        if from < r.end || parts.is_empty() && from == r.start {
            parts.push(from..r.end);
        }
        parts
    }

    /// Would replacing a range change hidden lines, or join one with another
    /// line?
    pub fn changes_hidden(&self, rope: &Rope, r: &Range<usize>, text: &[u8]) -> bool {
        let Some(h) = self.hidden.get(self.hidden.partition_point(|h| h.end <= r.start)) else {
            return false;
        };
        let whole = text.ends_with(b"\n") || text.is_empty() && rope.line_start(r.start) == r.start;
        r.end > h.start || r.end == h.start && !whole
    }

    pub fn columns(&self) -> Option<&Columns> {
        self.columns.as_ref()
    }

    /// Shows the text as a table.
    pub fn set_columns(&mut self, columns: Option<Columns>) {
        if self.columns != columns {
            self.columns = columns;
            self.widest.set(0.0);
            self.forget_layouts();
        }
    }

    /// End of the last buffer line shown together with `line`.
    fn display_end(&self, rope: &Rope, line: usize) -> (usize, Vec<Range<usize>>) {
        let start = rope.line_to_byte(line);
        let mut end = rope.line_end(start);
        let mut inside = Vec::new();
        for f in &self.folds[self.folds.partition_point(|f| f.start < start)..] {
            if f.start > end {
                break;
            }
            inside.push(f.clone());
            end = rope.line_end(f.end.max(f.start));
        }
        (end, inside)
    }

    fn build_layout(&self, rope: &Rope, line: usize) -> LineLayout {
        let start = rope.line_to_byte(line);
        let (end, folds) = self.display_end(rope, line);
        LineLayout::new(
            rope,
            line,
            start..end,
            &folds,
            &self.inline(&(start..end)),
            self.columns.as_ref(),
            &*self.measure,
            self.laid_out,
        )
    }

    fn is_giant(&self, rope: &Rope, line: usize) -> Option<Range<usize>> {
        let range = rope.line_range(line);
        (range.len() > GIANT && self.display_end(rope, line).1.is_empty()).then_some(range)
    }

    /// Layout of a display line and the row in it for a row of that line.
    /// Giant lines are laid out row by row.
    pub fn layout(&self, rope: &Rope, line: usize, row: usize) -> (Rc<LineLayout>, usize) {
        let giant = self.is_giant(rope, line);
        let key = (line, if giant.is_some() { row } else { 0 });
        let found = self.layouts.borrow().get(&key).cloned();
        let l = found.unwrap_or_else(|| {
            let l = Rc::new(match &giant {
                Some(range) => {
                    LineLayout::giant_row(rope, line, range.clone(), row, &*self.measure, self.laid_out)
                }
                None => self.build_layout(rope, line),
            });
            let mut cache = self.layouts.borrow_mut();
            if cache.len() > 4096 {
                cache.clear();
            }
            cache.insert(key, l.clone());
            self.widest.set(self.widest.get().max(l.width));
            l
        });
        let row = if giant.is_some() { 0 } else { row.min(l.rows.len() - 1) };
        (l, row)
    }

    /// Widest line seen so far.
    pub fn content_width(&self) -> f32 {
        if let Some(p) = &self.page {
            return p.size.0;
        }
        if self.wraps() { 0.0 } else { self.widest.get() }
    }

    /// In huge files lines turn out to be giant when they are first seen.
    pub fn discover_giants(&mut self, rope: &Rope, rows: Range<usize>) {
        if rope.len() <= MAX_WRAPPED {
            return;
        }
        let mut row = rows.start;
        let mut budget = 200;
        let before = self.row_count();
        while row < rows.end.min(self.rows.rows()) && budget > 0 {
            let (line, sub) = self.rows.line_of(row);
            let have = self.rows.rows_of(line);
            let want = self.count_rows(rope, line);
            if have != want {
                self.rows.splice(line, 1, &[(1, want)]);
            }
            row += want.max(1) - sub.min(want.max(1) - 1);
            budget -= 1;
        }
        if self.row_count() != before {
            self.arrange(rope);
        }
    }

    pub fn row_count(&self) -> usize {
        self.rows.rows()
    }

    /// Display line at a row and the row within that line.
    pub fn line_at_row(&self, row: usize) -> (usize, usize) {
        self.rows.line_of(row)
    }

    pub fn first_row(&self, line: usize) -> usize {
        self.rows.row_of(line)
    }

    fn row_start(&self, rope: &Rope, row: usize) -> usize {
        let (line, sub) = self.rows.line_of(row);
        let (l, sub) = self.layout(rope, line, sub);
        l.rows[sub].at
    }

    pub fn row_of(&self, rope: &Rope, at: usize) -> usize {
        self.locate(rope, at).0
    }

    /// Row and x position of a text position.
    pub fn locate(&self, rope: &Rope, at: usize) -> (usize, f32) {
        let line = self.display_line(rope, rope.byte_to_line(at));
        let first = self.rows.row_of(line);
        if let Some(range) = self.is_giant(rope, line) {
            let stride = giant_stride(&*self.measure, self.laid_out.wrap);
            let row = ((at - range.start) / stride).min(giant_rows(range.len(), stride) - 1);
            let (l, _) = self.layout(rope, line, row);
            return (first + row, l.locate(at).1);
        }
        let (row, x) = self.layout(rope, line, 0).0.locate(at);
        (first + row, x)
    }

    pub fn hit_row(&self, rope: &Rope, row: usize, x: f32, inside: bool) -> usize {
        let (line, sub) = self.rows.line_of(row);
        let (l, sub) = self.layout(rope, line, sub);
        l.hit(sub, x, inside)
    }

    /// Text position at a point of the text area, scrolling included.
    pub fn hit(&self, rope: &Rope, x: f32, y: f32) -> usize {
        let y = f64::from(y) + self.shown_y;
        if y < 0.0 {
            return 0;
        }
        let row = self.row_at(y) as usize;
        if row >= self.rows.rows() {
            return self.skip_hidden(rope, rope.len(), false);
        }
        self.hit_row(rope, row, x + self.scroll.0, false)
    }

    /// Rows at least partly visible.
    pub fn visible_rows(&self) -> Range<usize> {
        let first = self.row_at(self.shown_y.max(0.0)) as usize;
        let last = self.row_at((self.shown_y + f64::from(self.size.1)).max(0.0)).ceil() as usize;
        first.min(self.row_count())..last.min(self.row_count())
    }

    pub fn visible_range(&self, rope: &Rope) -> Range<usize> {
        let rows = self.visible_rows();
        if rows.is_empty() {
            return 0..rope.len();
        }
        let (last, _) = self.rows.line_of(rows.end - 1);
        self.row_start(rope, rows.start)..self.display_end(rope, last).0
    }

    pub fn max_scroll(&self) -> f64 {
        let h = f64::from(self.line_height());
        let content = self.content_height();
        let view = f64::from(self.size.1);
        if self.page.is_some() {
            return (content - view).max(0.0);
        }
        let past = if self.is_widget() { 0.0 } else { f64::from(self.options.scroll_past_end) };
        // Past the end, but the last line always stays visible.
        (content - view * (1.0 - past)).min(content - h).max(content - view).max(0.0)
    }

    /// Where the end of the text is just visible.
    pub fn end_scroll(&self) -> f64 {
        (self.content_height() - f64::from(self.size.1)).clamp(0.0, self.max_scroll())
    }

    pub fn clamp_scroll(&mut self) {
        self.scroll.1 = self.scroll.1.clamp(0.0, self.max_scroll());
        self.scroll.0 = self.scroll.0.max(0.0);
        if self.wraps() && self.page.is_none() {
            self.scroll.0 = 0.0;
        }
        if !self.options.smooth_scroll {
            self.shown_y = self.scroll.1;
        }
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f64) {
        self.scroll = (self.scroll.0 + dx, self.scroll.1 + dy);
        let past = if self.page.is_some() { 0.0 } else { self.measure.em() * 4.0 };
        let room = (self.content_width() - self.size.0 + past).max(0.0);
        self.scroll.0 = self.scroll.0.min(room);
        self.clamp_scroll();
        self.shown_y = self.scroll.1;
    }

    /// Scrolls as little as needed to show a position, or puts it in the
    /// middle when `center` or when it is far away.
    pub fn show(&mut self, rope: &Rope, at: usize, center: bool) {
        let (row, x) = self.locate(rope, at);
        let h = f64::from(self.line_height());
        let y = self.row_top(row);
        let view = f64::from(self.size.1);
        let margin = (h * 1.5).min((view - h) / 2.0).max(0.0);
        let (top, bottom) = (self.scroll.1, self.scroll.1 + view);
        let far = y < top - view || y > bottom + view;
        if center || (far && !self.is_widget()) {
            self.scroll.1 = y - (view - h) / 2.0;
        } else if y - margin < top {
            self.scroll.1 = y - margin;
        } else if y + h + margin > bottom {
            self.scroll.1 = y + h + margin - view;
        }
        if far {
            self.shown_y = self.scroll.1;
        }
        let em = self.measure.em();
        if x < self.scroll.0 + em {
            self.scroll.0 = (x - em * 4.0).max(0.0);
        } else if x + em * 2.0 > self.scroll.0 + self.size.0 {
            self.scroll.0 = x + em * 2.0 - self.size.0;
        }
        self.clamp_scroll();
    }

    /// Moves the visible position towards the target. Returns whether it is
    /// still moving. A line takes 50 ms, a page 150 ms, and with a key held
    /// down it is never more than a page behind.
    pub fn animate(&mut self, seconds: f32) -> bool {
        let page = f64::from(self.size.1);
        let left = (self.scroll.1 - self.shown_y).clamp(-page, page);
        let step = left.abs() * f64::from(1.0 - (-40.0 * seconds).exp());
        let step = step.max(f64::from(seconds * self.line_height() * 30.0));
        if left.abs() < 0.5 || step >= left.abs() {
            self.shown_y = self.scroll.1;
            return false;
        }
        self.shown_y = self.scroll.1 - left + step.copysign(left);
        true
    }

    /// Follows edits of the buffer.
    /// A line that no caret is on any more counts as one that someone wrote.
    pub fn leave_made_lines(&mut self, rope: &Rope) {
        let s = &self.selection;
        self.made_lines.retain(|l| s.iter().any(|r| r.b >= *l && r.b <= rope.line_end(*l)));
    }

    pub fn edited(&mut self, rope: &Rope, batch: &Batch, own: bool) {
        let top = (!own).then(|| self.top_line_after(batch));
        self.layouts.borrow_mut().clear();
        if !own {
            self.selection = self.selection.map(|r| batch.map_region(r));
        }
        for set in self.regions.values_mut() {
            for r in &mut set.regions {
                *r = batch.map_region(r);
            }
        }
        for line in &mut self.made_lines {
            *line = batch.map(*line, false);
        }
        for r in self.fields.iter_mut().flatten() {
            // Text typed into a field makes it grow.
            let (a, b) = (batch.map(r.begin(), false), batch.map(r.end(), true));
            *r = Region::new(a, b);
        }
        for p in &mut self.phantoms {
            p.region = batch.map_region(&p.region);
        }
        for c in &mut self.changes {
            c.at = c.at.map(|at| batch.map(at, false));
        }
        let folded = !self.folds.is_empty();
        self.folds = (self.folds.iter())
            .map(|f| batch.map(f.start, true)..batch.map(f.end, false))
            .filter(|f| f.end > f.start)
            .collect();
        let map = |r: &mut Range<usize>| {
            *r = batch.map(r.start, true)..batch.map(r.end, false);
            r.start < r.end
        };
        if let Some(c) = &mut self.columns {
            c.plain.retain_mut(|p| map(&mut p.0));
        }
        let hides = !self.hidden.is_empty();
        self.hidden.retain_mut(map);
        for e in batch.edits.iter().filter(|_| hides) {
            // A line that lost its line break is as visible as what follows.
            let i = self.hidden.partition_point(|h| h.end < e.new_start);
            for h in self.hidden[i..].iter_mut().take_while(|h| h.end <= e.new_end && h.end < rope.len()) {
                h.end = rope.line_start(h.end).max(h.start);
            }
        }
        self.hidden.retain(|h| !h.is_empty());
        if folded || hides || self.phantoms.iter().any(|p| p.place == Place::Inline) {
            self.look += 1;
        }
        let long = batch.edits.iter().any(|e| e.added > 10_000);
        let many = batch.edits.len() > 1000 || long;
        let simple = !self.wraps() && self.folds.is_empty() && self.hidden.is_empty();
        if folded || self.rows.lines() == 0 || hides && many || !simple && long {
            self.rebuild_rows(rope);
        } else {
            for (line, removed, added) in batch.lines() {
                let counts = if simple && added > 10_000 {
                    vec![(added + 1, 1)]
                } else if simple {
                    self.count_simple_rows(rope, line, added + 1)
                } else {
                    (line..=line + added).map(|l| (1, self.count_rows(rope, l))).collect()
                };
                self.rows.splice(line, removed + 1, &counts);
            }
            self.arrange(rope);
        }
        if self.rows.rows() == 0 {
            self.set_hidden(rope, vec![]);
        }
        if let Some((line, offset)) = top {
            let y = self.row_top(self.rows.row_of(line)) + offset;
            self.shown_y += y - self.scroll.1;
            self.scroll.1 = y;
        }
        self.clamp_scroll();
    }

    /// The line at the top edge, counted in the text after the edits, and how
    /// far its first row is scrolled out. Uses the old rows only.
    fn top_line_after(&self, batch: &Batch) -> (usize, f64) {
        let (line, _) = self.rows.line_of(self.row_at(self.scroll.1) as usize);
        let offset = self.scroll.1 - self.row_top(self.rows.row_of(line));
        let mut line = line;
        for e in batch.edits.iter().filter(|e| e.removed != e.added) {
            if e.line < line {
                line = (line + e.added).saturating_sub(e.removed).max(e.line);
            }
        }
        (line, offset)
    }

    /// Where a row begins, from the top of the text.
    pub fn row_top(&self, row: usize) -> f64 {
        row as f64 * f64::from(self.line_height()) + self.gaps.before(row)
    }

    /// The row at a height and which part of it. May be past the last row.
    pub fn row_at(&self, y: f64) -> f64 {
        self.gaps.row_at(y, f64::from(self.line_height()))
    }

    pub fn content_height(&self) -> f64 {
        if let Some(p) = &self.page {
            return f64::from(p.size.1);
        }
        self.row_count() as f64 * f64::from(self.line_height()) + self.gaps.total()
    }

    pub fn phantoms(&self) -> &[Phantom] {
        &self.phantoms
    }

    /// Replaces the phantoms that have a key.
    pub fn set_phantoms(&mut self, rope: &Rope, key: &str, mut new: Vec<Phantom>) {
        if new.is_empty() && !self.phantoms.iter().any(|p| &*p.key == key) {
            return;
        }
        // The same content still has the same size.
        let known: HashMap<_, _> =
            self.phantoms.iter().filter_map(|p| Some((p.html.clone(), p.size?))).collect();
        for p in &mut new {
            p.size = p.size.or_else(|| known.get(&p.html).copied());
        }
        self.change_phantoms(rope, |all| {
            all.retain(|p| &*p.key != key);
            all.append(&mut new);
        });
    }

    /// Takes the sizes of phantoms that were laid out.
    pub fn phantoms_measured(&mut self, rope: &Rope, sizes: &HashMap<u64, (f32, f32)>) {
        self.change_phantoms(rope, |all| {
            for p in all {
                p.size = sizes.get(&p.id).copied().or(p.size);
            }
        });
    }

    /// Changes phantoms and keeps the text at the top in place.
    fn change_phantoms(&mut self, rope: &Rope, change: impl FnOnce(&mut Vec<Phantom>)) {
        let top = self.top_position(rope);
        let mut lines = self.inline_lines(rope);
        change(&mut self.phantoms);
        self.phantoms.sort_by_key(|p| p.region.begin());
        lines.extend(self.inline_lines(rope));
        self.forget_layouts();
        self.recount(rope, lines);
        self.arrange(rope);
        self.restore_top(rope, top);
        self.clamp_scroll();
    }

    /// Lines whose number of rows depends on phantoms.
    fn inline_lines(&self, rope: &Rope) -> Vec<usize> {
        if !self.wraps() {
            return vec![];
        }
        let inline = self.phantoms.iter().filter(|p| p.place == Place::Inline);
        inline.map(|p| rope.byte_to_line(p.region.begin().min(rope.len()))).collect()
    }

    fn recount_inline(&mut self, rope: &Rope) {
        self.recount(rope, self.inline_lines(rope));
    }

    fn recount(&mut self, rope: &Rope, mut lines: Vec<usize>) {
        for l in &mut lines {
            *l = self.display_line(rope, *l);
        }
        lines.sort_unstable();
        lines.dedup();
        for line in lines {
            let n = self.count_rows(rope, line);
            if n != self.rows.rows_of(line) {
                self.rows.splice(line, 1, &[(1, n)]);
            }
        }
    }

    /// The phantoms inside of a line.
    fn inline(&self, line: &Range<usize>) -> Vec<Inline> {
        let from = self.phantoms.partition_point(|p| p.region.begin() < line.start);
        (self.phantoms[from..].iter())
            .take_while(|p| p.region.begin() <= line.end)
            .filter(|p| p.place == Place::Inline)
            .filter_map(|p| Some(Inline { at: p.region.begin(), width: p.size?.0, id: p.id }))
            .collect()
    }

    /// Makes room for phantoms that are below lines or higher than them.
    fn arrange(&mut self, rope: &Rope) {
        self.gaps.clear();
        let h = self.line_height();
        let mut changes = std::mem::take(&mut self.changes);
        let mut next = changes.iter_mut().peekable();
        while let Some(c) = next.next_if(|c| c.at.is_none()) {
            c.under = Some((None, 0.0));
            self.gaps.add_top(f64::from(c.rows() as f32 * h));
        }
        for i in 0..self.phantoms.len() {
            let p = &self.phantoms[i];
            let at = p.region.begin().min(rope.len());
            let height = match (p.place, p.size) {
                (Place::Inline, size) => size.map_or(0.0, |s| s.1 - h),
                (_, size) => size.map_or(0.0, |s| s.1),
            };
            let under = (height > 0.0 && !self.is_hidden(at)).then(|| self.row_of(rope, at));
            if let Some(row) = under {
                while let Some(c) = next.next_if(|c| self.row_below(rope, c).is_none_or(|r| r < row)) {
                    self.make_room(rope, c, h);
                }
            }
            self.phantoms[i].under = under.map(|row| (row, self.gaps.add(row, f64::from(height)) as f32));
        }
        for c in next {
            self.make_room(rope, c, h);
        }
        self.changes = changes;
    }

    fn is_hidden(&self, at: usize) -> bool {
        self.folds.iter().any(|f| f.start < at && at < f.end)
            || self.hidden[..self.hidden.partition_point(|h| h.start <= at)]
                .last()
                .is_some_and(|h| at < h.end)
    }

    /// The row that the old lines of a change go below.
    fn row_below(&self, rope: &Rope, c: &Shown) -> Option<usize> {
        c.at.map(|at| at.min(rope.len())).filter(|at| !self.is_hidden(*at)).map(|at| self.row_of(rope, at))
    }

    fn make_room(&mut self, rope: &Rope, c: &mut Shown, h: f32) {
        let row = self.row_below(rope, c);
        c.under = row.map(|row| (Some(row), self.gaps.add(row, f64::from(c.rows() as f32 * h)) as f32));
    }

    pub fn changes(&self) -> &[Shown] {
        &self.changes
    }

    /// Shows other changes. `of` tells later whether they are still right.
    pub(crate) fn set_changes(&mut self, rope: &Rope, of: (u64, u64, u64), mut new: Vec<Shown>) {
        let columns = self.columns.clone().map(|c| Columns { plain: vec![], ..c });
        for c in &mut new {
            let (start, end) = (c.hunk.old.start, c.hunk.old.end.min(c.hunk.old.start + MAX_OLD));
            let line = |l: usize| {
                let mut range = c.old.line_range(l);
                range.end = c.old.floor_char(range.end.min(range.start + MAX_OLD_LINE));
                LineLayout::new(&c.old, l, range, &[], &[], columns.as_ref(), &*self.measure, self.laid_out)
            };
            c.lines = (start..end).map(line).collect::<Vec<_>>().into_iter().map(Rc::new).collect();
            let widest = c.lines.iter().map(|l| l.width).fold(self.widest.get(), f32::max);
            self.widest.set(widest);
        }
        let top = self.top_position(rope);
        self.changes = new;
        self.changes_of = of;
        self.arrange(rope);
        self.restore_top(rope, top);
        self.clamp_scroll();
    }

    pub(crate) fn changes_of(&self) -> (u64, u64, u64) {
        self.changes_of
    }

    /// Where the old lines of a change begin, from the top of the text.
    pub fn change_top(&self, c: &Shown) -> Option<f64> {
        Some(match c.under? {
            (Some(row), dy) => self.row_top(row) + f64::from(self.line_height() + dy),
            // Those above the text are in order.
            (None, _) => {
                let before = self.changes.iter().take_while(|o| !std::ptr::eq(*o, c));
                f64::from(before.map(|c| c.rows() as f32).sum::<f32>() * self.line_height())
            }
        })
    }

    pub fn folds(&self) -> &[Range<usize>] {
        &self.folds
    }

    pub fn fold(&mut self, rope: &Rope, ranges: impl IntoIterator<Item = Range<usize>>) -> bool {
        let before = self.folds.clone();
        let shown = |r: &Range<usize>| self.hidden_at(rope.line_start(r.start)).is_none();
        let new: Vec<_> = ranges.into_iter().filter(|r| r.end > r.start && shown(r)).collect();
        self.folds.extend(new);
        self.folds.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
        let mut merged: Vec<Range<usize>> = Vec::new();
        for f in self.folds.drain(..) {
            match merged.last_mut() {
                Some(last) if f.start < last.end => last.end = last.end.max(f.end),
                _ => merged.push(f),
            }
        }
        self.folds = merged;
        self.folds_changed(rope, before)
    }

    /// Opens the folds that touch any of the ranges.
    pub fn unfold(&mut self, rope: &Rope, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
        let before = self.folds.clone();
        let hit = |f: &Range<usize>| ranges.iter().any(|r| r.start <= f.end && f.start <= r.end);
        let opened = self.folds.iter().filter(|f| hit(f)).cloned().collect();
        self.folds.retain(|f| !hit(f));
        self.folds_changed(rope, before);
        opened
    }

    fn folds_changed(&mut self, rope: &Rope, before: Vec<Range<usize>>) -> bool {
        if self.folds == before {
            return false;
        }
        let top = self.top_position(rope);
        self.forget_layouts();
        self.rebuild_rows(rope);
        self.restore_top(rope, top);
        self.clamp_scroll();
        true
    }

    /// Opens folds that a cursor is strictly inside of, and shows its line.
    pub fn reveal_selection(&mut self, rope: &Rope) {
        if !self.hidden.is_empty() {
            let mut hidden = self.hidden.clone();
            for r in self.selection.iter() {
                let line = rope.line_start(r.b);
                let i = hidden.partition_point(|h| h.end <= line);
                if let Some(h) = hidden.get(i).cloned().filter(|h| h.start <= line) {
                    let next = (rope.line_end(line) + 1).min(rope.len());
                    let parts = [h.start..line, next..h.end];
                    hidden.splice(i..=i, parts.into_iter().filter(|p| !p.is_empty()));
                }
            }
            self.set_hidden(rope, hidden);
        }
        if self.folds.is_empty() {
            return;
        }
        let inside: Vec<Range<usize>> = (self.folds.iter())
            .filter(|f| self.selection.iter().any(|r| f.start < r.b && r.b < f.end))
            .cloned()
            .collect();
        if !inside.is_empty() {
            let inner: Vec<Range<usize>> = inside.iter().map(|f| f.start + 1..f.end - 1).collect();
            self.unfold(rope, &inner);
        }
    }

    /// Called when the number of lines becomes known in a huge file.
    pub fn index_changed(&mut self, rope: &Rope, top: usize) {
        self.forget_layouts();
        self.rebuild_rows(rope);
        let offset = self.scroll.1 - self.row_top(self.row_at(self.scroll.1) as usize);
        self.restore_top(rope, (top, offset));
    }

    /// First visible byte, to be kept across changes of the row index.
    pub fn top_byte(&self, rope: &Rope) -> usize {
        self.top_position(rope).0
    }
}

fn count_tabs(text: &[u8]) -> usize {
    memchr::memchr_iter(b'\t', text).count()
}
