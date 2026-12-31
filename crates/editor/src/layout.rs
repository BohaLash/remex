//! From text to rows on the screen.

use remex_text::Rope;
use std::ops::Range;

/// Lines longer than this are cut into rows of a fixed number of bytes, which
/// keeps files with a single enormous line usable.
pub const GIANT: usize = 16 * 1024;
const GIANT_ROW: usize = 2048;

/// Widths of a font at its current size.
pub trait Measure {
    /// Width of one grapheme cluster.
    fn width(&self, cluster: &str) -> f32;
    /// Height of a row, including line padding.
    fn line_height(&self) -> f32;
    fn em(&self) -> f32 {
        self.width(" ")
    }
}

/// Every character is a fixed number of units wide. For tests.
pub struct Grid(pub f32, pub f32);

impl Measure for Grid {
    fn width(&self, cluster: &str) -> f32 {
        self.0 * cluster.chars().next().map_or(0.0, |c| if is_wide(c) { 2.0 } else { 1.0 })
    }

    fn line_height(&self) -> f32 {
        self.1
    }
}

pub fn is_wide(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD)
}

/// Characters that attach to the one before.
pub fn is_extender(c: char) -> bool {
    // The blocks of Indian scripts have their vowel signs at the same places.
    if let 0x900..=0xD7F = c as u32 {
        return matches!(c as u32 % 0x80, 0x01..=0x03 | 0x3C | 0x3E..=0x4D | 0x51..=0x57 | 0x62 | 0x63);
    }
    matches!(c as u32, 0x300..=0x36F | 0x483..=0x489 | 0x591..=0x5BD | 0x610..=0x61A | 0x64B..=0x65F
        | 0xE31 | 0xE34..=0xE3A | 0xE47..=0xE4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF
        | 0x200C | 0x200D | 0x20D0..=0x20FF | 0x302A..=0x302F | 0x3099 | 0x309A | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F | 0xE0100..=0xE01EF)
}

/// End of the grapheme cluster at the start of `text`. A simplification of
/// the Unicode rules that covers marks, emoji sequences and flags.
pub fn cluster_len(text: &str) -> usize {
    let mut chars = text.char_indices();
    let Some((_, first)) = chars.next() else { return 0 };
    let flag = |c: char| matches!(c as u32, 0x1F1E6..=0x1F1FF);
    // Consonants join after a sign that takes away the vowel.
    let conjunct = |a: char, b: char| {
        let (a, b) = (a as u32, b as u32);
        a / 0x80 == b / 0x80
            && matches!(a, 0x94D | 0x9CD | 0xACD | 0xC4D)
            && (0x15..=0x39).contains(&(b % 0x80))
    };
    let mut prev = first;
    let mut flags = usize::from(flag(first));
    for (i, c) in chars {
        let joined = is_extender(c)
            || prev == '\u{200D}'
            || conjunct(prev, c)
            || (flag(c) && flag(prev) && flags % 2 == 1);
        if !joined || first.is_ascii_control() {
            return i;
        }
        flags += usize::from(flag(c));
        prev = c;
    }
    text.len()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GlyphKind {
    Text,
    Tab,
    /// Shown as its code, like `<0x00>`.
    Control,
    /// Stands for folded text.
    Fold,
    /// Space for HTML of a plugin, without any text.
    Phantom(u64),
}

/// One cluster of a laid out line.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    /// Absolute position and length in bytes.
    pub at: usize,
    pub len: usize,
    pub x: f32,
    pub width: f32,
    pub kind: GlyphKind,
}

/// HTML inside of a line: its position, width and id.
#[derive(Clone, Copy, Debug)]
pub struct Inline {
    pub at: usize,
    pub width: f32,
    pub id: u64,
}

/// Columns of a table: the cells of each begin below each other, whatever the
/// text has in between. All widths are in widths of a space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Columns {
    pub separator: u8,
    pub quote: Option<u8>,
    pub widths: Vec<f32>,
    /// Columns with their cells at the right edge.
    pub right: Vec<usize>,
    /// Space between a separator and the next column.
    pub gap: f32,
    /// Text in which nothing is a separator, in order, such as cells with line
    /// breaks. Lines that begin in it start at the column with this number.
    pub plain: Vec<(Range<usize>, usize)>,
}

#[derive(PartialEq)]
enum Quotes {
    /// Only blanks since the start of the cell.
    Before,
    Inside,
    /// The next quote either begins another cell or belongs to the last one.
    After,
    No,
}

/// Puts the cells of a line into columns while it is laid out.
struct Cells<'a> {
    columns: &'a Columns,
    plain: &'a [(Range<usize>, usize)],
    em: f32,
    column: usize,
    /// Where the column begins.
    left: f32,
    /// The first glyph of the cell.
    first: usize,
    quotes: Quotes,
}

impl<'a> Cells<'a> {
    fn new(columns: &'a Columns, start: usize, em: f32) -> Cells<'a> {
        let plain = &columns.plain[columns.plain.partition_point(|p| p.0.end <= start)..];
        let column = plain.first().filter(|p| p.0.start <= start).map_or(0, |p| p.1);
        let before = columns.widths.iter().take(column).map(|w| w + 1.0 + columns.gap);
        let left = before.sum::<f32>() * em;
        Cells { columns, plain, em, column, left, first: 0, quotes: Quotes::Before }
    }

    /// Follows the last glyph, which has the byte `b`.
    fn next(&mut self, glyphs: &mut [Glyph], x: &mut f32, b: u8) {
        let n = glyphs.len();
        let at = glyphs[n - 1].at;
        while self.plain.first().is_some_and(|p| p.0.end <= at) {
            self.plain = &self.plain[1..];
        }
        let is_plain = self.plain.first().is_some_and(|p| p.0.start <= at);
        let quote = Some(b) == self.columns.quote;
        self.quotes = match self.quotes {
            _ if is_plain => Quotes::No,
            Quotes::Inside if quote => Quotes::After,
            Quotes::Inside => return,
            Quotes::Before | Quotes::After if quote => Quotes::Inside,
            Quotes::Before if b == b' ' => Quotes::Before,
            _ => Quotes::No,
        };
        if is_plain || b != self.columns.separator {
            return;
        }
        let last = &mut glyphs[n - 1];
        if last.kind == GlyphKind::Tab {
            *x += self.em - last.width;
            last.width = self.em;
        }
        self.align(glyphs, x, 1.0);
        let gap = self.columns.gap * self.em;
        if let Some(width) = self.columns.widths.get(self.column) {
            self.left += (width + 1.0) * self.em + gap;
            let to = self.left.max(*x + gap);
            glyphs[n - 1].width += to - *x;
            *x = to;
        }
        self.column += 1;
        self.first = n;
        self.quotes = Quotes::Before;
    }

    /// Moves the cell to the right edge if it belongs there. `more` is the
    /// width of what follows it.
    fn align(&self, glyphs: &mut [Glyph], x: &mut f32, more: f32) {
        let width =
            self.columns.widths.get(self.column).filter(|_| self.columns.right.contains(&self.column));
        let Some(width) = width else { return };
        let room = self.left + (width + more) * self.em - *x;
        if room > 0.0 && self.first < glyphs.len() {
            glyphs[self.first..].iter_mut().for_each(|g| g.x += room);
            if let Some(before) = self.first.checked_sub(1) {
                glyphs[before].width += room;
            }
            *x += room;
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RowStart {
    pub glyph: usize,
    /// First byte of the row.
    pub at: usize,
}

/// A line of the view, which spans several buffer lines if some are folded.
#[derive(Debug)]
pub struct LineLayout {
    pub line: usize,
    /// Without the final line break.
    pub range: Range<usize>,
    pub glyphs: Vec<Glyph>,
    pub rows: Vec<RowStart>,
    pub width: f32,
    /// For giant lines: the first of `glyphs` rows, of this many in total.
    pub giant: Option<usize>,
}

impl Glyph {
    fn phantom(p: &Inline) -> Glyph {
        Glyph { at: p.at, len: 0, x: 0.0, width: p.width, kind: GlyphKind::Phantom(p.id) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutOptions {
    pub tab_size: usize,
    /// Width to wrap at, or infinity.
    pub wrap: f32,
    /// Indent wrapped rows like the line they belong to.
    pub indent_wrapped: bool,
}

impl LineLayout {
    /// Lays out the visible parts of a line; `segments` alternate between
    /// text and the folded ranges after them. Wrapped lines have no columns.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        rope: &Rope,
        line: usize,
        range: Range<usize>,
        folds: &[Range<usize>],
        inline: &[Inline],
        columns: Option<&Columns>,
        m: &dyn Measure,
        o: LayoutOptions,
    ) -> LineLayout {
        let mut inline = inline.iter().peekable();
        let mut l = LineLayout {
            line,
            range: range.clone(),
            glyphs: Vec::with_capacity(range.len().min(GIANT)),
            rows: vec![RowStart { glyph: 0, at: range.start }],
            width: 0.0,
            giant: None,
        };
        let em = m.em();
        let tab = em * o.tab_size.max(1) as f32;
        let mut ascii = [f32::NAN; 128];
        let mut cells = columns.filter(|_| o.wrap.is_infinite()).map(|c| Cells::new(c, range.start, em));
        let mut x = cells.as_ref().map_or(0.0, |c| c.left);
        // Where the row could be broken: glyph index after a break character.
        let mut breaks = 0;
        let mut indent: Option<f32> = None;
        let mut at = range.start;
        let next_fold = folds.iter().map(Some).chain([None]);
        for fold in next_fold {
            let end = fold.map_or(range.end, |f| f.start);
            let text = rope.text_lossless(at..end);
            let mut i = 0;
            while i < text.len() {
                while let Some(p) = inline.next_if(|p| p.at <= at + i) {
                    l.push(&mut x, &mut breaks, &mut indent, o, Glyph::phantom(p), b'x');
                }
                let b = text.as_bytes()[i];
                let next_ascii = text.as_bytes().get(i + 1).is_none_or(u8::is_ascii);
                let (len, width, kind) = match b {
                    b'\t' => (1, tab - x % tab, GlyphKind::Tab),
                    // Files edited on disk keep the line endings of Windows.
                    b'\r' if at + i + 1 == range.end => (1, 0.0, GlyphKind::Tab),
                    0..0x20 | 0x7F => (1, em * 6.0, GlyphKind::Control),
                    _ if b < 0x80 && next_ascii => {
                        let w = &mut ascii[b as usize];
                        if w.is_nan() {
                            *w = m.width(&text[i..=i]);
                        }
                        (1, *w, GlyphKind::Text)
                    }
                    _ => {
                        let len = cluster_len(&text[i..]);
                        (len, m.width(&text[i..i + len]), GlyphKind::Text)
                    }
                };
                l.push(
                    &mut x,
                    &mut breaks,
                    &mut indent,
                    o,
                    Glyph { at: at + i, len, x: 0.0, width, kind },
                    b,
                );
                if let Some(c) = &mut cells {
                    c.next(&mut l.glyphs, &mut x, b);
                }
                i += len;
            }
            let hidden = fold.map_or(range.end, |f| f.end);
            while let Some(p) = inline.next_if(|p| p.at < hidden || (fold.is_none() && p.at == hidden)) {
                if p.at <= end {
                    l.push(&mut x, &mut breaks, &mut indent, o, Glyph::phantom(p), b'x');
                }
            }
            if let Some(f) = fold {
                let g = Glyph { at: f.start, len: f.len(), x: 0.0, width: em * 3.0, kind: GlyphKind::Fold };
                l.push(&mut x, &mut breaks, &mut indent, o, g, b'x');
                at = f.end;
            }
        }
        if let Some(c) = cells {
            c.align(&mut l.glyphs, &mut x, 0.0);
        }
        l.width = l.width.max(x);
        l
    }

    fn push(
        &mut self,
        x: &mut f32,
        breaks: &mut usize,
        indent: &mut Option<f32>,
        o: LayoutOptions,
        mut g: Glyph,
        first: u8,
    ) {
        let blank = first == b' ' || first == b'\t';
        if indent.is_none() && !blank {
            *indent = Some(if o.indent_wrapped && *x < o.wrap * 0.6 { *x } else { 0.0 });
        }
        let row = self.rows[self.rows.len() - 1].glyph;
        // Blanks may hang over the edge.
        if *x + g.width > o.wrap && !blank && self.glyphs.len() > row {
            let cut = if *breaks > row { *breaks } else { self.glyphs.len() };
            let left = indent.unwrap_or(0.0);
            self.width = self.width.max(self.glyphs.get(cut).map_or(*x, |g| g.x));
            let shift = self.glyphs.get(cut).map_or(*x, |g| g.x) - left;
            for g in &mut self.glyphs[cut..] {
                g.x -= shift;
            }
            *x -= shift;
            self.rows.push(RowStart { glyph: cut, at: self.glyphs.get(cut).map_or(g.at, |g| g.at) });
        }
        g.x = *x;
        *x += g.width;
        self.glyphs.push(g);
        if blank || matches!(first, b'-' | b',' | b'/' | b';' | b')') || first >= 0xE3 {
            *breaks = self.glyphs.len();
        }
    }

    /// Lays out one row of a giant line.
    pub fn giant_row(
        rope: &Rope,
        line: usize,
        range: Range<usize>,
        row: usize,
        m: &dyn Measure,
        o: LayoutOptions,
    ) -> LineLayout {
        let part = giant_row_range(rope, &range, row, giant_stride(m, o.wrap));
        let mut l =
            LineLayout::new(rope, line, part, &[], &[], None, m, LayoutOptions { wrap: f32::INFINITY, ..o });
        l.giant = Some(row);
        l
    }

    pub fn row_glyphs(&self, row: usize) -> &[Glyph] {
        let start = self.rows[row].glyph;
        let end = self.rows.get(row + 1).map_or(self.glyphs.len(), |r| r.glyph);
        &self.glyphs[start..end]
    }

    /// Row and x position of a byte offset.
    pub fn locate(&self, at: usize) -> (usize, f32) {
        // Positions are before the HTML at the same place.
        let i = self.glyphs.partition_point(|g| g.at + g.len <= at && !(g.len == 0 && g.at == at));
        let row = self.rows.partition_point(|r| r.glyph <= i) - 1;
        match self.glyphs.get(i) {
            // Inside of folded text the position is that of the fold.
            Some(g) => (row, g.x),
            None => (row, self.glyphs.last().map_or(0.0, |g| g.x + g.width)),
        }
    }

    /// Byte offset closest to `x` in a row. With `inside`, the character that
    /// covers `x` instead.
    pub fn hit(&self, row: usize, x: f32, inside: bool) -> usize {
        let glyphs = self.row_glyphs(row);
        let split = if inside { 1.0 } else { 0.5 };
        for g in glyphs {
            if x < g.x + g.width * split {
                return g.at;
            }
        }
        match glyphs.last() {
            // The end of a wrapped row already belongs to the next one.
            Some(g) if row + 1 < self.rows.len() => g.at,
            Some(g) => g.at + g.len,
            None => self.rows[row].at,
        }
    }
}

pub fn giant_stride(m: &dyn Measure, wrap: f32) -> usize {
    if wrap.is_finite() { ((wrap / m.em()) as usize).clamp(20, GIANT_ROW) } else { GIANT_ROW }
}

pub fn giant_rows(len: usize, stride: usize) -> usize {
    len.div_ceil(stride).max(1)
}

pub fn giant_row_range(rope: &Rope, line: &Range<usize>, row: usize, stride: usize) -> Range<usize> {
    let start = rope.floor_char((line.start + row * stride).min(line.end));
    let end = rope.floor_char((line.start + (row + 1) * stride).min(line.end));
    start..end.max(start)
}

/// Number of rows of every line, as runs of equal counts.
#[derive(Debug, Default)]
pub struct RowIndex {
    blocks: Vec<Block>,
}

#[derive(Debug, Default)]
struct Block {
    /// Lines and the rows each of them has.
    runs: Vec<(usize, usize)>,
    lines: usize,
    rows: usize,
}

const BLOCK_RUNS: usize = 256;

impl RowIndex {
    pub fn new(counts: impl IntoIterator<Item = (usize, usize)>) -> RowIndex {
        let mut index = RowIndex::default();
        let mut runs = Vec::new();
        for run in counts {
            push_run(&mut runs, run);
            if runs.len() > BLOCK_RUNS {
                let last = runs.pop().unwrap();
                index.blocks.push(Block::new(std::mem::replace(&mut runs, vec![last])));
            }
        }
        index.blocks.push(Block::new(runs));
        index
    }

    /// The same without the rows of some lines, which are in order.
    pub fn without(&self, lines: impl IntoIterator<Item = Range<usize>>) -> RowIndex {
        let mut lines = lines.into_iter().peekable();
        let (mut at, mut out) = (0, Vec::new());
        for &(mut n, rows) in self.blocks.iter().flat_map(|b| &b.runs) {
            while n > 0 {
                while lines.next_if(|l| l.end <= at).is_some() {}
                let (to, rows) = match lines.peek() {
                    Some(l) if l.start <= at => (l.end, 0),
                    l => (l.map_or(usize::MAX, |l| l.start), rows),
                };
                let same = n.min(to - at);
                out.push((same, rows));
                (at, n) = (at + same, n - same);
            }
        }
        RowIndex::new(out)
    }

    pub fn lines(&self) -> usize {
        self.blocks.iter().map(|b| b.lines).sum()
    }

    pub fn rows(&self) -> usize {
        self.blocks.iter().map(|b| b.rows).sum()
    }

    /// First row of a line.
    pub fn row_of(&self, mut line: usize) -> usize {
        let mut row = 0;
        for b in &self.blocks {
            if line >= b.lines {
                line -= b.lines;
                row += b.rows;
                continue;
            }
            for &(n, rows) in &b.runs {
                if line < n {
                    return row + line * rows;
                }
                line -= n;
                row += n * rows;
            }
        }
        row
    }

    /// Line at a row and the row within it. Rows past the end give the last
    /// line that is visible.
    pub fn line_of(&self, mut row: usize) -> (usize, usize) {
        let total = self.rows();
        row = row.min(total.saturating_sub(1));
        let mut line = 0;
        for b in &self.blocks {
            if row >= b.rows {
                row -= b.rows;
                line += b.lines;
                continue;
            }
            for &(n, rows) in &b.runs {
                if row < n * rows {
                    return (line + row / rows, row % rows);
                }
                row -= n * rows;
                line += n;
            }
        }
        (line.saturating_sub(1), 0)
    }

    pub fn rows_of(&self, mut line: usize) -> usize {
        for b in &self.blocks {
            if line >= b.lines {
                line -= b.lines;
                continue;
            }
            for &(n, rows) in &b.runs {
                if line < n {
                    return rows;
                }
                line -= n;
            }
        }
        1
    }

    /// Replaces `removed` lines from `line` on.
    pub fn splice(&mut self, line: usize, removed: usize, counts: &[(usize, usize)]) {
        let mut first = 0;
        let mut from = 0;
        while from + 1 < self.blocks.len() && line >= first + self.blocks[from].lines {
            first += self.blocks[from].lines;
            from += 1;
        }
        let mut to = from;
        let mut covered = first + self.blocks.get(from).map_or(0, |b| b.lines);
        while covered < line + removed && to + 1 < self.blocks.len() {
            to += 1;
            covered += self.blocks[to].lines;
        }
        let mut runs = Vec::new();
        let mut at = first;
        let old: Vec<(usize, usize)> = self
            .blocks
            .get(from..=to)
            .unwrap_or_default()
            .iter()
            .flat_map(|b| b.runs.iter().copied())
            .collect();
        let mut added = false;
        for (n, rows) in old {
            let end = at + n;
            push_run(&mut runs, (line.min(end).saturating_sub(at), rows));
            if !added && end >= line {
                counts.iter().for_each(|c| push_run(&mut runs, *c));
                added = true;
            }
            push_run(&mut runs, (end.saturating_sub((line + removed).max(at)), rows));
            at = end;
        }
        if !added {
            counts.iter().for_each(|c| push_run(&mut runs, *c));
        }
        let blocks: Vec<Block> = if runs.is_empty() {
            vec![Block::default()]
        } else {
            runs.chunks(BLOCK_RUNS).map(|c| Block::new(c.to_vec())).collect()
        };
        let to = (to + 1).min(self.blocks.len());
        self.blocks.splice(from..to, blocks);
    }
}

impl Block {
    fn new(runs: Vec<(usize, usize)>) -> Block {
        let lines = runs.iter().map(|r| r.0).sum();
        let rows = runs.iter().map(|r| r.0 * r.1).sum();
        Block { runs, lines, rows }
    }
}

fn push_run(runs: &mut Vec<(usize, usize)>, (lines, rows): (usize, usize)) {
    match runs.last_mut() {
        _ if lines == 0 => {}
        Some(last) if last.1 == rows => last.0 += lines,
        _ => runs.push((lines, rows)),
    }
}
