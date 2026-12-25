//! Commands about whole lines: indentation, comments, sorting and so on.

use crate::app::App;
use crate::cmd_text::Changes;
use crate::motion as m;
use crate::region::{Region, Selection};
use crate::view::ViewId;
use remex_syntax::ScopeStack;
use remex_text::Rope;
use std::ops::Range;

/// Starts of all lines touched by the selection. A line whose very start is
/// the end of a selection does not count.
fn selected_lines(rope: &Rope, s: &Selection) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for r in s.iter() {
        let mut at = rope.line_start(r.begin());
        loop {
            if out.last().is_none_or(|l| *l < at) {
                out.push(at);
            }
            let end = rope.line_end(at);
            if end >= rope.len() || end + 1 > r.end() || (end + 1 == r.end() && !r.is_empty()) {
                break;
            }
            at = end + 1;
        }
    }
    out
}

/// Ranges of consecutive selected lines, without the last line break.
fn blocks(rope: &Rope, s: &Selection) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for start in selected_lines(rope, s) {
        let end = rope.line_end(start);
        match out.last_mut() {
            Some(last) if last.end + 1 == start => last.end = end,
            _ => out.push(start..end),
        }
    }
    out
}

struct Indenter {
    scopes: ScopeStack,
}

impl Indenter {
    fn at(app: &mut App, v: ViewId, at: usize) -> Indenter {
        Indenter { scopes: app.buffer_mut(v).scope_at(at) }
    }

    fn matches(&self, app: &App, key: &str, line: &str) -> bool {
        app.prefs.metadata.regex(key, self.scopes).is_some_and(|re| re.is_match(line))
    }

    /// Does the line after this one belong deeper?
    fn opens(&self, app: &App, line: &str) -> bool {
        self.matches(app, "increaseIndentPattern", line)
            && !self.matches(app, "disableIndentNextLinePattern", line)
    }

    fn opens_one(&self, app: &App, line: &str) -> bool {
        self.matches(app, "bracketIndentNextLinePattern", line)
    }

    fn closes(&self, app: &App, line: &str) -> bool {
        self.matches(app, "decreaseIndentPattern", line)
    }

    /// Columns a line should have, judging from the lines before it.
    fn expected(&self, app: &App, rope: &Rope, line_start: usize, tab: usize) -> usize {
        let text = rope.text(line_start..rope.line_end(line_start));
        let Some(before) = previous_line(rope, line_start) else { return 0 };
        let prev = rope.text(before.clone());
        let mut columns = m::indent_columns(&prev, tab);
        if self.opens(app, &prev) || self.opens_one(app, &prev) {
            columns += tab;
        } else if let Some(above) = previous_line(rope, before.start) {
            let above = rope.text(above);
            // The line before was indented for itself only.
            if self.opens_one(app, &above) && !self.opens(app, &above) {
                columns = columns.min(m::indent_columns(&above, tab));
            }
        }
        if self.closes(app, &text) {
            columns = columns.saturating_sub(tab);
        }
        columns
    }
}

/// The closest line above that is not blank.
fn previous_line(rope: &Rope, line_start: usize) -> Option<Range<usize>> {
    let mut end = line_start.checked_sub(1)?;
    loop {
        let start = rope.line_start(end);
        if !rope.text(start..end.min(start + 4096)).trim().is_empty() {
            return Some(start..end);
        }
        end = start.checked_sub(1)?;
    }
}

const MAX_LINE: usize = 64 * 1024;

pub fn new_line(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let view = app.view(v);
    let (o, s) = (view.options.clone(), view.selection.clone());
    let auto = view.settings.bool("auto_indent", true);
    let smart = view.settings.bool("smart_indent", true);
    let trim = view.settings.bool("trim_automatic_white_space", true);
    // A file that stays on disk keeps its own line breaks.
    let b = app.buffer(v);
    let crlf = b.huge.is_some() && b.line_ending == remex_text::LineEnding::Windows;
    let mut changes: Changes = Vec::with_capacity(s.len());
    for r in s.iter() {
        let start = rope.line_start(r.begin());
        let mut text = if crlf { "\r\n".to_owned() } else { "\n".to_owned() };
        let mut range = r.range();
        if auto && r.begin() - start < MAX_LINE {
            let before = rope.text(start..r.begin());
            let blank = before.trim().is_empty();
            let mut columns = m::indent_columns(&before, o.tab_size);
            if smart && !blank {
                let i = Indenter::at(app, v, r.begin());
                if i.opens(app, &before) || i.opens_one(app, &before) {
                    columns += o.tab_size;
                } else if let Some(above) = previous_line(&rope, start) {
                    let above = rope.text(above);
                    if i.opens_one(app, &above) && !i.opens(app, &above) {
                        columns = columns.min(m::indent_columns(&above, o.tab_size));
                    }
                }
            }
            text.push_str(&m::indent_text(columns, &o));
            // Blanks after the cursor would add to the indentation.
            while matches!(rope.byte_at(range.end), Some(b' ' | b'\t')) {
                range.end += 1;
            }
            if trim && blank && r.is_empty() {
                range.start = start;
            }
        }
        if changes.last().is_none_or(|c| c.0.end <= range.start) {
            changes.push((range, text.into_bytes()));
        }
    }
    let batch = app.edit(v, &changes);
    if !batch.is_empty() {
        app.select(v, batch.edits.iter().map(|e| Region::caret(e.new_end)).collect());
    }
}

/// Moves a closing bracket or keyword back when it was just completed.
pub fn after_insert(app: &mut App, v: ViewId, text: &str) {
    let settings = &app.view(v).settings;
    if text.len() > 4 || app.view(v).is_widget() || !settings.bool("smart_indent", true) {
        return;
    }
    let s = app.view(v).selection.clone();
    if s.len() > 100 {
        return;
    }
    let o = app.view(v).options.clone();
    let rope = app.rope(v);
    let mut changes: Changes = Vec::new();
    for r in s.iter().filter(|r| r.is_empty()) {
        let start = rope.line_start(r.b);
        if r.b - start > 1000 || r.b < start + text.len() {
            continue;
        }
        let line = rope.text(start..rope.line_end(r.b).min(start + 2000));
        let col = r.b - start;
        let Some(old) = line.get(..col - text.len()).zip(line.get(col..)).map(|(a, b)| format!("{a}{b}"))
        else {
            continue;
        };
        let i = Indenter::at(app, v, start);
        if !i.closes(app, &line) || i.closes(app, &old) {
            continue;
        }
        let want = i.expected(app, &rope, start, o.tab_size);
        let first = m::first_non_blank(&rope, start);
        if want < m::indent_columns(&line, o.tab_size) && changes.last().is_none_or(|c| c.0.end < start) {
            changes.push((start..first, m::indent_text(want, &o).into_bytes()));
        }
    }
    if !changes.is_empty() {
        app.edit(v, &changes);
    }
}

pub fn shift(app: &mut App, v: ViewId, right: bool) {
    let rope = app.rope(v);
    let o = app.view(v).options.clone();
    let before = app.view(v).selection.clone();
    let lines = selected_lines(&rope, &before);
    let many = lines.len() > 1;
    let mut changes: Changes = Vec::new();
    for start in lines {
        let first = m::first_non_blank(&rope, start);
        if right {
            if !(many && first == rope.line_end(start)) {
                changes.push((start..start, m::indent_text(o.tab_size, &o).into_bytes()));
            }
        } else if first > start {
            // One tab, or as many spaces.
            let blank = rope.text(start..first);
            let spaces = blank.bytes().take(o.tab_size).take_while(|b| *b == b' ').count();
            changes.push((start..start + if blank.starts_with('\t') { 1 } else { spaces }, vec![]));
        }
    }
    let batch = app.edit(v, &changes);
    // Selections from the start of a line still have all of it.
    app.set_selection(
        v,
        before.map(|r| match r.is_empty() {
            true => batch.map_region(r),
            false => r.with_range(batch.map(r.begin(), false)..batch.map(r.end(), true)),
        }),
    );
}

/// Gives lines the indentation that fits those before. With `force`, carets
/// get at least one level, so that Tab always does something.
pub fn reindent(app: &mut App, v: ViewId, force: bool) {
    let o = app.view(v).options.clone();
    let mut rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let least = if force && !s.has_text() { o.tab_size } else { 0 };
    let count = selected_lines(&rope, &s).len();
    for n in 0..count {
        // Each line depends on the result for those before.
        let Some(&start) = selected_lines(&rope, &app.view(v).selection.clone()).get(n) else { break };
        let first = m::first_non_blank(&rope, start);
        // Blank lines get their indentation only for a caret.
        if first == rope.line_end(start) && s.has_text() {
            continue;
        }
        if first == rope.line_end(start) && start == 0 && least == 0 {
            continue;
        }
        let i = Indenter::at(app, v, start);
        let columns = i.expected(app, &rope, start, o.tab_size).max(least);
        // As deep as the line before means with the same characters.
        let same = previous_line(&rope, start)
            .map(|l| rope.text(l.start..m::first_non_blank(&rope, l.start)))
            .filter(|t| m::indent_columns(t, o.tab_size) == columns);
        let want = same.unwrap_or_else(|| m::indent_text(columns, &o)).into_bytes();
        if want != rope.bytes(start..first) {
            let before = app.view(v).selection.clone();
            let batch = app.edit(v, &[(start..first, want)]);
            app.set_selection(v, before.map(|r| batch.map_replaced(r)));
            rope = app.rope(v);
        }
    }
}

pub fn toggle_comment(app: &mut App, v: ViewId, block: bool) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let mut changes: Changes = Vec::new();
    // Carets between the marks of a new and empty comment.
    let mut inside: Vec<(usize, usize)> = Vec::new();
    for r in s.iter() {
        let at = m::first_non_blank(&rope, rope.line_start(r.begin()));
        let scopes = app.buffer_mut(v).scope_at(at.min(rope.line_end(at)));
        let c = app.prefs.metadata.comments(scopes);
        let done = if let Some(done) = remove_block_comment(app, v, r.range(), &c.block) {
            done
        } else if let Some(done) = remove_line_comments(&rope, r, &c.line) {
            done
        } else if !c.line.is_empty() && (!block || c.block.is_empty()) {
            line_comment(&rope, r, &c.line)
        } else if let Some((start, end, _)) = c.block.first() {
            let line = m::first_non_blank(&rope, rope.line_start(r.b))..rope.line_end(r.b);
            // Without marks for lines a selection within one stands for all of it.
            let whole = !block && r.end() <= rope.line_end(r.begin());
            if whole && let Some(done) = remove_block_comment(app, v, line.clone(), &c.block) {
                done
            } else if r.is_empty() && (block || line.is_empty()) {
                inside.push((r.b, start.len()));
                vec![(r.b..r.b, format!("{start}{end}").into_bytes())]
            } else {
                let range = if whole { line } else { r.range() };
                let (start, end) = (start.clone().into_bytes(), end.clone().into_bytes());
                vec![(range.start..range.start, start), (range.end..range.end, end)]
            }
        } else {
            vec![]
        };
        for change in done {
            if changes.last().is_none_or(|c| c.0.end <= change.0.start && c.0 != change.0) {
                changes.push(change);
            }
        }
    }
    let batch = app.edit(v, &changes);
    if !batch.is_empty() && !inside.is_empty() {
        let regions = s.iter().map(|r| match inside.iter().find(|x| r.is_empty() && x.0 == r.b) {
            Some((at, len)) => Region::caret(batch.map(*at, false) + len),
            None => batch.map_region(r),
        });
        app.select(v, regions.collect());
    }
}

/// What removes the marks of the block comment that a range is in.
fn remove_block_comment(
    app: &mut App,
    v: ViewId,
    range: Range<usize>,
    all: &[(String, String, bool)],
) -> Option<Changes> {
    if all.is_empty() {
        return None;
    }
    // From one of the marks the comment is wider than their own scope.
    let comment = remex_syntax::Selector::new("comment");
    let own = crate::cmd_select::scope_range(app, v, range.start);
    let wide = crate::cmd_select::matching_range(app, v, range.start, &comment);
    [own, wide].into_iter().find_map(|whole| remove_marks(&app.rope(v), &range, whole, all))
}

fn remove_marks(
    rope: &Rope,
    range: &Range<usize>,
    whole: Range<usize>,
    all: &[(String, String, bool)],
) -> Option<Changes> {
    if range.end > whole.end || whole.len() > 1 << 20 {
        return None;
    }
    let text = rope.text(whole.clone());
    let trimmed = text.trim_end();
    all.iter().find_map(|(s, e, _)| {
        // The blanks that belong to the marks may be missing.
        [(&s[..], &e[..]), (s.trim(), e.trim())].into_iter().find_map(|(s, e)| {
            let fits = trimmed.len() >= s.len() + e.len() && trimmed.starts_with(s) && trimmed.ends_with(e);
            let end = whole.start + trimmed.len();
            fits.then(|| vec![(whole.start..whole.start + s.len(), vec![]), (end - e.len()..end, vec![])])
        })
    })
}

/// What removes the marks of line comments, if all lines with text have them.
fn remove_line_comments(rope: &Rope, r: &Region, markers: &[(String, bool)]) -> Option<Changes> {
    let starts =
        |at: usize, marker: &str| rope.bytes(at..(at + marker.len()).min(rope.len())) == marker.as_bytes();
    let found = |line: usize| {
        let at = m::first_non_blank(rope, line);
        markers.iter().find_map(|(mark, _)| {
            // The blank after the marker may be missing.
            let bare = mark.trim_end();
            starts(at, mark)
                .then_some(mark.len())
                .or(starts(at, bare).then_some(bare.len()))
                .map(|n| (at..at + n, vec![]))
        })
    };
    let mut lines = selected_lines(rope, &Selection::single(*r));
    lines.retain(|l| m::first_non_blank(rope, *l) < rope.line_end(*l));
    lines.into_iter().map(found).collect::<Option<Changes>>().filter(|c| !c.is_empty())
}

fn line_comment(rope: &Rope, r: &Region, markers: &[(String, bool)]) -> Changes {
    let lines = selected_lines(rope, &Selection::single(*r));
    let filled: Vec<usize> =
        lines.iter().copied().filter(|l| m::first_non_blank(rope, *l) < rope.line_end(*l)).collect();
    let (marker, no_indent) = &markers[0];
    let targets = if filled.is_empty() { lines } else { filled };
    let column = targets.iter().map(|l| m::first_non_blank(rope, *l) - l).min().unwrap_or(0);
    let column = if *no_indent { 0 } else { column };
    targets.into_iter().map(|l| (l + column..l + column, marker.as_bytes().to_vec())).collect()
}

/// Joins lines with a blank between them, but not inside of brackets.
pub fn join(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let mut changes: Changes = Vec::new();
    let is_blank = |at: usize| matches!(rope.byte_at(at), Some(b' ' | b'\t'));
    for r in s.iter() {
        let mut end = rope.line_end(r.begin());
        while end < rope.len() && (end < r.end() || end == rope.line_end(r.begin())) {
            let mut start = end;
            while start > rope.line_start(end) && is_blank(start - 1) {
                start -= 1;
            }
            // Selected lines without text go away together.
            let mut next = m::first_non_blank(&rope, end + 1);
            while next < r.end() && rope.byte_at(next) == Some(b'\n') {
                next = m::first_non_blank(&rope, next + 1);
            }
            let opening = start > 0 && matches!(rope.byte_at(start - 1), Some(b'(' | b'[' | b'{'));
            let tight = opening || matches!(rope.byte_at(next), None | Some(b')' | b']' | b'}' | b'\n'));
            if changes.last().is_none_or(|c| c.0.end <= start) {
                changes.push((start..next, if tight { vec![] } else { b" ".to_vec() }));
            }
            end = rope.line_end(next);
        }
    }
    let batch = app.edit(v, &changes);
    if batch.is_empty() {
        return;
    }
    let regions = s.iter().map(|r| match batch.edits.iter().find(|e| e.old_end > r.b) {
        Some(e) if r.is_empty() => Region::caret(e.new_start),
        _ => {
            let inside = !batch.edits.iter().any(|e| e.start == r.end());
            r.with_range(batch.map(r.begin(), false)..batch.map(r.end(), inside))
        }
    });
    app.select(v, regions.collect());
}

/// Puts copies of the selected texts before them, and of the line of each caret.
pub fn duplicate(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let mut changes: Changes = Vec::new();
    for r in s.iter() {
        let (at, text) = match r.is_empty() {
            true => {
                let line = rope.line_start(r.b)..rope.line_end(r.b);
                (line.start, [rope.bytes(line), b"\n".to_vec()].concat())
            }
            false => (r.begin(), rope.bytes(r.range())),
        };
        // Several carets in a line make as many copies.
        match changes.iter_mut().rev().find(|c| c.0.start == at) {
            Some(c) => c.1.extend(text),
            None => changes.push((at..at, text)),
        }
    }
    changes.sort_by_key(|c| c.0.start);
    let batch = app.edit(v, &changes);
    if batch.is_empty() {
        return;
    }
    let mut line = (usize::MAX, 0);
    let regions = s.iter().map(|r| {
        let new = batch.map_region(r);
        let start = rope.line_start(r.b);
        if !r.is_empty() {
            return new;
        }
        // Each caret stays below its own copy.
        line = if line.0 == start { (start, line.1 + 1) } else { (start, 1) };
        let copies = s.iter().filter(|x| x.is_empty() && rope.line_start(x.b) == start).count();
        Region::caret(new.b - (copies - line.1) * (rope.line_end(r.b) + 1 - start))
    });
    app.select(v, regions.collect());
}

/// Moves the selected lines up or down by one.
pub fn swap(app: &mut App, v: ViewId, up: bool) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let blocks = blocks(&rope, &s);
    if up && blocks[0].start == 0 || !up && blocks[blocks.len() - 1].end >= rope.len() {
        return;
    }
    let mut changes: Changes = Vec::new();
    let mut moves: Vec<(Range<usize>, isize)> = Vec::new();
    for b in &blocks {
        let (other, range) = if up {
            let other = rope.line_start(b.start - 1)..b.start - 1;
            (other.clone(), other.start..b.end)
        } else {
            let other = b.end + 1..rope.line_end(b.end + 1);
            (other.clone(), b.start..other.end)
        };
        let (block, line) = (rope.bytes(b.clone()), rope.bytes(other.clone()));
        let text = if up { [&block[..], b"\n", &line] } else { [&line[..], b"\n", &block] }.concat();
        let by = (other.len() + 1) as isize;
        moves.push((b.clone(), if up { -by } else { by }));
        if let Some(last) = changes.last_mut().filter(|c| c.0.end >= range.start) {
            // Neighbouring blocks are never closer than a line.
            debug_assert!(last.0.end <= range.start);
        }
        changes.push((range, text));
    }
    app.edit(v, &changes);
    let regions = s.iter().map(|r| {
        let by = moves.iter().find(|(b, _)| b.start <= r.begin() && r.begin() <= b.end).map_or(0, |b| b.1);
        Region::new((r.a as isize + by).max(0) as usize, (r.b as isize + by).max(0) as usize)
    });
    app.select(v, regions.collect());
}

/// Rewrites the selected lines, or all lines without a selection. Those without
/// text around them stay where they are.
fn rewrite_lines(app: &mut App, v: ViewId, f: impl Fn(&mut Vec<String>)) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let blocks = if s.has_text() {
        // The line at the end counts even if nothing of it is selected.
        let mut out: Vec<Range<usize>> = Vec::new();
        for r in s.iter().filter(|r| !r.is_empty()) {
            let range = rope.line_start(r.begin())..rope.line_end(r.end());
            match out.last_mut() {
                Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
                _ => out.push(range),
            }
        }
        out
    } else {
        vec![0..rope.len()]
    };
    let mut changes: Changes = Vec::new();
    for b in blocks {
        let text = rope.text(b.clone());
        let body = text.trim();
        let start = b.start + (body.as_ptr() as usize - text.as_ptr() as usize);
        let range = rope.line_start(start)..rope.line_end(start + body.len());
        let mut lines: Vec<String> = rope.text(range.clone()).split('\n').map(str::to_owned).collect();
        f(&mut lines);
        changes.push((range, lines.join("\n").into_bytes()));
    }
    let batch = app.edit(v, &changes);
    if !batch.is_empty() {
        app.select(v, batch.edits.iter().map(|e| Region::new(e.new_start, e.new_end)).collect());
    }
}

pub fn sort(app: &mut App, v: ViewId, case: bool, reverse: bool, unique: bool) {
    rewrite_lines(app, v, |lines| {
        if case {
            lines.sort()
        } else {
            lines.sort_by_cached_key(|l| l.to_lowercase())
        }
        if reverse {
            lines.reverse();
        }
        if unique {
            lines.dedup();
        }
    });
}

pub fn permute(app: &mut App, v: ViewId, op: &str) {
    rewrite_lines(app, v, |lines| permute_list(lines, op));
}

pub fn permute_list(list: &mut Vec<String>, op: &str) {
    match op {
        "reverse" => list.reverse(),
        "unique" => {
            let mut seen = std::collections::HashSet::new();
            list.retain(|l| seen.insert(l.clone()));
        }
        "shuffle" => {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let mut x = now.map_or(1, |d| d.as_nanos() as u64) | 1;
            for i in (1..list.len()).rev() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                list.swap(i, (x % (i as u64 + 1)) as usize);
            }
        }
        _ => {}
    }
}

/// Reorders the selected pieces of text among themselves.
pub fn permute_selection(app: &mut App, v: ViewId, f: impl Fn(&mut Vec<String>)) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    if !s.has_text() {
        return;
    }
    let mut texts: Vec<String> = s.iter().map(|r| rope.text(r.range())).collect();
    f(&mut texts);
    texts.resize(s.len(), String::new());
    let changes: Changes = s.iter().zip(texts).map(|(r, t)| (r.range(), t.into_bytes())).collect();
    let batch = app.edit(v, &changes);
    if !batch.is_empty() {
        let new = |r: &Region| r.with_range(batch.map(r.begin(), false)..batch.map(r.end(), true));
        app.select(v, s.iter().map(new).collect());
    }
}

/// These begin a new item of a list at the start of a line, even many of them.
const MARKS: &str = "#*-+>:./;%•@\"'&!_,?\\";

/// A line of a paragraph: where its words begin, after blanks and the marker
/// of a comment, and whether it has such a marker.
struct WrapLine {
    range: Range<usize>,
    body: usize,
    comment: bool,
}

/// The part of a line that marks an item of a list, with the blanks behind it.
fn list_mark(body: &str) -> usize {
    let mark = body.len() - body.trim_start_matches(|c| MARKS.contains(c)).len();
    let rest = &body[mark..];
    if mark == 0 { 0 } else { mark + rest.len() - rest.trim_start().len() }
}

/// Splits the lines around a position into paragraphs. Comments, code and the
/// items of lists are apart.
fn paragraphs(app: &mut App, v: ViewId, at: usize) -> Vec<Vec<WrapLine>> {
    let rope = app.rope(v);
    let all = m::paragraph(&rope, at);
    let scopes = app.buffer_mut(v).scope_at(m::first_non_blank(&rope, all.start));
    let markers = app.prefs.metadata.comments(scopes).line;
    let mut out: Vec<Vec<WrapLine>> = Vec::new();
    let mut start = all.start;
    for line in rope.text(all).split('\n') {
        let blank = line.len() - line.trim_start().len();
        let marker =
            markers.iter().map(|m| m.0.trim_end()).find(|m| line[blank..].starts_with(m)).unwrap_or("");
        let after = &line[blank + marker.len()..];
        let body = line.len() - after.trim_start().len();
        let new =
            WrapLine { range: start..start + line.len(), body: start + body, comment: !marker.is_empty() };
        start += line.len() + 1;
        match out.last_mut() {
            Some(p) if p[0].comment == new.comment && list_mark(&line[body..]) == 0 => p.push(new),
            _ => out.push(vec![new]),
        }
    }
    out
}

/// Fills the lines of the selected paragraphs up to some width. Only the space
/// between words changes, so cursors stay at theirs.
pub fn wrap(app: &mut App, v: ViewId, width: Option<i64>) {
    let view = app.view(v);
    let ruler = view.settings.get("rulers").and_then(|r| r.items().first()?.as_i64());
    let fixed = Some(view.options.wrap_width as i64).filter(|w| *w > 0);
    let width = width.filter(|w| *w > 0).or(fixed).or(ruler).unwrap_or(78) as usize;
    let tab = view.options.tab_size;
    let rope = app.rope(v);
    let mut wanted: Vec<Vec<WrapLine>> = Vec::new();
    for r in app.view(v).selection.to_vec() {
        let mut at = r.begin();
        loop {
            for p in paragraphs(app, v, at) {
                let (start, end) = (p[0].range.start, p[p.len() - 1].range.end);
                let is_new = wanted.last().is_none_or(|w| w[0].range.start < start);
                if is_new && start < r.end().max(r.begin() + 1) && r.begin() <= end {
                    wanted.push(p);
                }
            }
            at = m::paragraph(&rope, at).end + 1;
            if at >= r.end() || at >= rope.len() {
                break;
            }
        }
    }
    let columns =
        |s: &str, from: usize| s.chars().fold(from, |n, c| if c == '\t' { n + tab - n % tab } else { n + 1 });
    let mut changes: Changes = Vec::new();
    for p in wanted {
        let prefix = rope.text(p[0].range.start..p[0].body);
        let hang = list_mark(&rope.text(p[0].body..p[0].range.end));
        let hang = rope.text(p[0].body..p[0].body + hang).chars().count();
        let next = prefix.clone() + &" ".repeat(hang);
        let mut column = columns(&prefix, 0);
        let mut last: Option<usize> = None;
        for line in &p {
            let text = rope.text(line.body..line.range.end);
            for word in text.split_whitespace() {
                let start = line.body + (word.as_ptr() as usize - text.as_ptr() as usize);
                let len = word.chars().count();
                if let Some(end) = last {
                    let fits = column + 1 + len <= width;
                    let gap = if fits { " ".to_owned() } else { format!("\n{next}") };
                    column = if fits { column + 1 } else { columns(&next, 0) };
                    if rope.text(end..start) != gap {
                        changes.push((end..start, gap.into_bytes()));
                    }
                }
                column += len;
                last = Some(start + word.len());
            }
        }
    }
    let before = app.view(v).selection.clone();
    let batch = app.edit(v, &changes);
    app.set_selection(
        v,
        before.map(|r| r.with_range(batch.map(r.begin(), false)..batch.map(r.end(), false))),
    );
}

pub fn convert_tabs(app: &mut App, v: ViewId, expand: bool, set: bool) {
    let o = app.view(v).options.clone();
    let rope = app.rope(v);
    let mut changes: Changes = Vec::new();
    let mut start = 0;
    let text = rope.text(0..rope.len());
    for line in text.split_inclusive('\n') {
        let blank = line.len() - line.trim_start_matches([' ', '\t']).len();
        let lead = &line[..blank];
        let columns = m::indent_columns(lead, o.tab_size);
        let new = if expand {
            " ".repeat(columns)
        } else {
            "\t".repeat(columns / o.tab_size) + &" ".repeat(columns % o.tab_size)
        };
        if new != lead {
            changes.push((start..start + blank, new.into_bytes()));
        }
        start += line.len();
    }
    app.edit(v, &changes);
    if set {
        app.view_mut(v).settings.set("translate_tabs_to_spaces", expand.into());
        app.view_setting_changed(v, "translate_tabs_to_spaces");
    }
}

pub fn trim(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let range = if s.has_text() { s.first().begin()..s.last().end() } else { 0..rope.len() };
    let base = rope.line_start(range.start);
    let text = rope.text_lossless(base..rope.line_end(range.end));
    let mut changes: Changes = Vec::new();
    let mut at = base;
    for line in text.split('\n') {
        let keep = line.trim_end_matches([' ', '\t']).len();
        if keep < line.len() {
            changes.push((at + keep..at + line.len(), vec![]));
        }
        at += line.len() + 1;
    }
    app.edit(v, &changes);
}

/// The deeper lines right below a line, up to the end of the last one.
pub fn indented_block(rope: &Rope, at: usize, tab: usize) -> Option<Range<usize>> {
    let start = rope.line_start(at);
    let next = rope.line_end(at) + 1;
    if next > rope.len() || rope.text(next..rope.line_end(next)).trim().is_empty() {
        return None;
    }
    crate::cmd_fold::foldable(rope, start, tab)
}

/// Where the lines that belong to a line end: deeper ones, and in a block also
/// those as deep.
fn block_end(rope: &Rope, at: usize, tab: usize) -> usize {
    let columns = |start: usize| {
        let text = rope.text(start..rope.line_end(start).min(start + 4096));
        (!text.trim().is_empty()).then(|| m::indent_columns(&text, tab))
    };
    let level = columns(rope.line_start(at)).unwrap_or(0);
    let mut out = rope.line_end(at);
    let mut end = out;
    while end < rope.len() {
        let start = end + 1;
        end = rope.line_end(start);
        match columns(start) {
            Some(c) if c > level || c == level && level > 0 => out = end,
            None => {}
            _ => break,
        }
    }
    out
}

/// Puts brackets around what follows in the block of each cursor, in place of
/// the selected text.
pub fn wrap_block(app: &mut App, v: ViewId, begin: &str, end: &str) {
    let rope = app.rope(v);
    let tab = app.view(v).options.tab_size;
    let s = app.view(v).selection.clone();
    let (mut changes, mut ends): (Changes, Changes) = (Vec::new(), Vec::new());
    for r in s.iter() {
        changes.push((r.range(), begin.as_bytes().to_vec()));
        let start = rope.line_start(r.begin());
        let indent = rope.text(start..m::first_non_blank(&rope, start).min(r.begin()));
        let (at, close) = (block_end(&rope, r.end(), tab), format!("\n{indent}{end}"));
        match ends.iter_mut().find(|c| c.0.start == at) {
            Some(c) => c.1.extend(close.into_bytes()),
            None => ends.push((at..at, close.into_bytes())),
        }
    }
    changes.extend(ends);
    // At the end of a line what opens comes before what closes.
    changes.sort_by_key(|c| (c.0.start, c.0.end, c.1.starts_with(b"\n")));
    let batch = app.edit(v, &changes);
    if !batch.is_empty() {
        let carets = s.iter().map(|r| Region::caret(batch.map(r.begin(), false) + begin.len()));
        app.select(v, carets.collect());
    }
}
