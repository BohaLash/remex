//! Folding by indentation, scopes and selection.

use crate::app::App;
use crate::motion as m;
use crate::view::ViewId;
use remex_syntax::Selector;
use remex_text::Rope;
use std::ops::Range;

/// Lines to look at for the end of an indented block.
const REACH: usize = 200_000;

fn columns(rope: &Rope, start: usize, tab: usize) -> Option<usize> {
    let text = rope.text(start..rope.line_end(start).min(start + 1024));
    (!text.trim().is_empty()).then(|| m::indent_columns(&text, tab))
}

/// What can be folded behind the line starting at `start`: the more deeply
/// indented lines that follow.
pub fn foldable(rope: &Rope, start: usize, tab: usize) -> Option<Range<usize>> {
    let level = columns(rope, start, tab)?;
    let from = rope.line_end(start);
    let (mut at, mut end) = (from, from);
    for _ in 0..REACH {
        if at >= rope.len() {
            break;
        }
        let next = at + 1;
        match columns(rope, next, tab) {
            Some(c) if c <= level => break,
            Some(_) => end = rope.line_end(next),
            None => {}
        }
        at = rope.line_end(next);
    }
    (end > from).then_some(from..end)
}

/// Quick check for the marks in the gutter.
pub fn is_foldable(rope: &Rope, start: usize, tab: usize) -> bool {
    let Some(level) = columns(rope, start, tab) else { return false };
    let mut at = rope.line_end(start);
    for _ in 0..50 {
        if at >= rope.len() {
            return false;
        }
        if let Some(c) = columns(rope, at + 1, tab) {
            return c > level;
        }
        at = rope.line_end(at + 1);
    }
    false
}

/// The innermost pair of fold scopes around a position.
fn scope_fold(app: &mut App, v: ViewId, at: usize) -> Option<Range<usize>> {
    let root = app.buffer_mut(v).scope_at(at);
    let rules = app.prefs.metadata.fold_scopes(root);
    let b = app.buffer_mut(v);
    let (from, to) =
        (b.rope.line_start(at.saturating_sub(100_000)), b.rope.line_end((at + 100_000).min(b.rope.len())));
    if rules.is_empty() || b.highlighter.is_done() && to - from == 0 {
        return None;
    }
    let runs = b.scopes_in(from..to);
    let rope = b.rope.clone();
    let mut best: Option<Range<usize>> = None;
    for rule in &rules {
        let (mut open, mut start) = (Vec::new(), from);
        for (end, scopes) in &runs {
            if rule.begin.matches(*scopes) {
                open.push(*end);
            } else if rule.end.matches(*scopes)
                && let Some(o) = open.pop()
                && o <= at
                && at <= start
                && rope.byte_to_line(o) != rope.byte_to_line(start)
            {
                let mut stop = start;
                if rule.exclude_newlines {
                    while stop > o && matches!(rope.byte_at(stop - 1), Some(b'\n' | b' ' | b'\t')) {
                        stop -= 1;
                    }
                }
                if best.as_ref().is_none_or(|b| stop - o < b.len()) {
                    best = Some(o..stop);
                }
            }
            start = *end;
        }
    }
    best
}

pub fn fold(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let tab = app.view(v).options.tab_size;
    let mut ranges = Vec::new();
    for r in app.view(v).selection.clone().iter() {
        if !r.is_empty() {
            ranges.push(r.range());
            continue;
        }
        if let Some(range) = scope_fold(app, v, r.b) {
            ranges.push(range);
            continue;
        }
        // The line itself opens a block, or it is inside of one.
        let mut line = rope.line_start(r.b);
        let level = columns(&rope, line, tab).unwrap_or(0);
        let mut found = foldable(&rope, line, tab);
        while found.is_none() && level > 0 && line > 0 {
            line = rope.line_start(line - 1);
            if columns(&rope, line, tab).is_some_and(|c| c < level) {
                found = foldable(&rope, line, tab);
                break;
            }
        }
        ranges.extend(found);
    }
    let carets: Vec<_> = ranges.iter().map(|r| crate::region::Region::caret(r.start)).collect();
    if !carets.is_empty() && !app.view(v).selection.has_text() {
        app.select(v, carets);
    }
    let (view, b) = app.both(v);
    view.fold(&b.rope, ranges);
}

pub fn unfold(app: &mut App, v: ViewId) {
    let ranges: Vec<Range<usize>> = app.view(v).selection.iter().map(|r| r.range()).collect();
    let (view, b) = app.both(v);
    view.unfold(&b.rope, &ranges);
}

pub fn unfold_all(app: &mut App, v: ViewId) {
    let (view, b) = app.both(v);
    view.unfold(&b.rope, &[0..b.rope.len()]);
}

pub fn by_level(app: &mut App, v: ViewId, level: usize) {
    unfold_all(app, v);
    let rope = app.rope(v);
    let tab = app.view(v).options.tab_size;
    let want = (level.max(1) - 1) * tab;
    let (mut ranges, mut at) = (Vec::new(), 0);
    while at < rope.len() {
        if columns(&rope, at, tab) == Some(want)
            && let Some(r) = foldable(&rope, at, tab)
        {
            at = r.end + 1;
            ranges.push(r);
        } else {
            at = rope.line_end(at) + 1;
        }
    }
    let (view, b) = app.both(v);
    view.fold(&b.rope, ranges);
}

pub fn tag_attributes(app: &mut App, v: ViewId) {
    let len = app.buffer(v).rope.len();
    let selector = Selector::new("meta.tag - punctuation.definition.tag - entity.name.tag");
    let b = app.buffer_mut(v);
    let (mut start, mut open, mut ranges) = (0, None, Vec::new());
    for (end, scopes) in b.scopes_in(0..len) {
        if selector.matches(scopes) {
            open.get_or_insert(start);
        } else if let Some(o) = open.take() {
            ranges.push(o..start);
        }
        start = end;
    }
    let rope = b.rope.clone();
    app.view_mut(v).fold(&rope, ranges.into_iter().filter(|r| r.len() > 1));
}

/// Folds or unfolds at the line of a position, as the gutter does.
pub fn toggle_at(app: &mut App, v: ViewId, at: usize) {
    let tab = app.view(v).options.tab_size;
    let (view, b) = app.both(v);
    let line = b.rope.line_start(at)..b.rope.line_end(at);
    let folded = view.folds().iter().any(|f| f.start >= line.start && f.start <= line.end);
    if folded {
        view.unfold(&b.rope, &[line]);
    } else if let Some(r) = foldable(&b.rope, line.start, tab) {
        view.fold(&b.rope, [r]);
    }
}
