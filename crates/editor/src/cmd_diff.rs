//! Changes since the file was saved, or since Git got it, shown in the gutter.

use crate::app::App;
use crate::highlight::Highlighter;
use crate::layout::LineLayout;
use crate::region::Region;
use crate::view::ViewId;
use remex_config::Value;
use remex_text::Rope;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

/// Lines that differ: `old` in the reference, `new` in the buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// A change that is shown with the lines from before, which are below the ones
/// from now.
pub struct Shown {
    pub hunk: Hunk,
    /// All of the text from before.
    pub old: Rope,
    /// The parts of lines that differ, before and now.
    pub parts: (Vec<Range<usize>>, Vec<Range<usize>>),
    /// What it is below; nothing if that is the top of the text.
    pub(crate) at: Option<usize>,
    pub lines: Vec<Rc<LineLayout>>,
    /// The row it is below, and how far.
    pub(crate) under: Option<(Option<usize>, f32)>,
}

impl Shown {
    fn new(old: &Rope, new: &Rope, hunk: Hunk) -> Shown {
        let at = hunk.new.end.checked_sub(1).map(|l| new.line_range(l).end);
        let parts = parts(old, new, &hunk);
        Shown { hunk, old: old.clone(), parts, at, lines: vec![], under: None }
    }

    pub fn rows(&self) -> usize {
        self.lines.iter().map(|l| l.rows.len()).sum()
    }
}

/// Larger texts are not compared.
pub const MAX: usize = 4 << 20;

/// Texts with less than this between their common start and end are compared
/// at once.
const QUICK: usize = 128 << 10;

fn line_hashes(rope: &Rope, range: Range<usize>) -> Vec<u64> {
    let text = rope.bytes(range);
    text.split(|b| *b == b'\n')
        .map(|l| {
            let mut h = DefaultHasher::new();
            l.hash(&mut h);
            h.finish()
        })
        .collect()
}

/// Whole lines that contain all differences, in both texts.
fn differing(old: &Rope, new: &Rope) -> (Range<usize>, Range<usize>) {
    let (same, same_end) = old.common(new);
    let start = new.line_start(same);
    let end = |r: &Rope| r.line_end(r.len() - same_end);
    (start..end(old), start..end(new))
}

pub fn diff(old: &Rope, new: &Rope) -> Vec<Hunk> {
    diff_within(old, new, MAX).unwrap_or_default()
}

/// Nothing if there is more than `max` to compare.
fn diff_within(old: &Rope, new: &Rope, max: usize) -> Option<Vec<Hunk>> {
    if old.same(new) || old.len() > MAX || new.len() > MAX {
        return Some(vec![]);
    }
    let (a, b) = differing(old, new);
    if a.len().max(b.len()) > max {
        return None;
    }
    let first = new.byte_to_line(b.start);
    let mut out = Vec::new();
    compare(&line_hashes(old, a), &line_hashes(new, b), first, first, &mut out);
    Some(out)
}

/// Splits at lines that are unique in both parts, like patience diff.
fn compare(a: &[u64], b: &[u64], a0: usize, b0: usize, out: &mut Vec<Hunk>) {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b, a0, b0) = (&a[prefix..], &b[prefix..], a0 + prefix, b0 + prefix);
    let suffix = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - suffix], &b[..b.len() - suffix]);
    if a.is_empty() && b.is_empty() {
        return;
    }
    let anchors = if a.is_empty() || b.is_empty() { vec![] } else { anchors(a, b) };
    if anchors.is_empty() {
        out.push(Hunk { old: a0..a0 + a.len(), new: b0..b0 + b.len() });
        return;
    }
    let (mut i, mut j) = (0, 0);
    for (x, y) in anchors {
        compare(&a[i..x], &b[j..y], a0 + i, b0 + j, out);
        (i, j) = (x + 1, y + 1);
    }
    compare(&a[i..], &b[j..], a0 + i, b0 + j, out);
}

/// Longest increasing run of lines that occur once on each side.
fn anchors(a: &[u64], b: &[u64]) -> Vec<(usize, usize)> {
    let mut seen: HashMap<u64, (usize, usize, usize, usize)> = HashMap::new();
    for (i, h) in a.iter().enumerate() {
        let e = seen.entry(*h).or_default();
        (e.0, e.1) = (e.0 + 1, i);
    }
    for (j, h) in b.iter().enumerate() {
        if let Some(e) = seen.get_mut(h) {
            (e.2, e.3) = (e.2 + 1, j);
        }
    }
    let mut pairs: Vec<(usize, usize)> =
        seen.values().filter(|e| e.0 == 1 && e.2 == 1).map(|e| (e.1, e.3)).collect();
    pairs.sort_unstable();
    let (mut tails, mut before): (Vec<usize>, Vec<Option<usize>>) = (Vec::new(), vec![None; pairs.len()]);
    for i in 0..pairs.len() {
        let at = tails.partition_point(|t| pairs[*t].1 < pairs[i].1);
        before[i] = at.checked_sub(1).map(|p| tails[p]);
        if at == tails.len() { tails.push(i) } else { tails[at] = i }
    }
    let mut out = Vec::new();
    let mut at = tails.last().copied();
    while let Some(i) = at {
        out.push(pairs[i]);
        at = before[i];
    }
    out.reverse();
    out
}

/// Are changes of interest at all?
pub fn is_on(app: &App, v: ViewId) -> bool {
    app.view(v).settings.get("mini_diff").is_none_or(|m| m.truthy())
}

/// What a text is compared with.
pub fn reference(app: &App, v: ViewId) -> Option<&Rope> {
    let r = app.buffer(v).reference();
    let is_auto = app.view(v).settings.str("mini_diff") == Some("auto");
    let wanted = is_on(app, v) && !(is_auto && r.git.is_none() && r.given.is_none());
    r.text().filter(|_| wanted)
}

pub fn hunks(app: &App, v: ViewId) -> Vec<Hunk> {
    reference(app, v).map_or(vec![], |r| diff(r, &app.buffer(v).rope))
}

/// The same, or nothing if it would take long.
pub fn quick_hunks(app: &App, v: ViewId) -> Option<Vec<Hunk>> {
    reference(app, v).map_or(Some(vec![]), |r| diff_within(r, &app.buffer(v).rope, QUICK))
}

pub fn go(app: &mut App, v: ViewId, forward: bool) {
    let hunks = hunks(app, v);
    let rope = app.rope(v);
    let line = rope.byte_to_line(app.view(v).selection.first().b);
    let next = if forward {
        hunks.iter().find(|h| h.new.start > line).or(hunks.first())
    } else {
        hunks.iter().rev().find(|h| h.new.start < line).or(hunks.last())
    };
    if let Some(h) = next {
        app.add_jump(v);
        app.select(v, vec![Region::caret(rope.line_to_byte(h.new.start))]);
    }
}

/// Changes in the selected lines and at the cursors.
fn selected(app: &App, v: ViewId) -> Vec<Hunk> {
    let rope = &app.buffer(v).rope;
    let lines = |r: &Region| rope.byte_to_line(r.begin())..=rope.byte_to_line(r.end());
    let lines: Vec<_> = app.view(v).selection.iter().map(lines).collect();
    let mut hunks = hunks(app, v);
    // Deleted lines were before the line where they are missing.
    hunks.retain(|h| {
        lines.iter().any(|l| h.new.start <= *l.end() && h.new.end.max(h.new.start + 1) > *l.start())
    });
    hunks
}

/// Restores the text of these changes.
pub fn revert(app: &mut App, v: ViewId) {
    let Some(old) = reference(app, v).cloned() else { return };
    let rope = app.rope(v);
    let range = |rope: &Rope, l: &Range<usize>| rope.line_to_byte(l.start)..rope.line_to_byte(l.end);
    let changes: Vec<(Range<usize>, Vec<u8>)> = selected(app, v)
        .into_iter()
        .map(|h| (range(&rope, &h.new), old.bytes(range(&old, &h.old))))
        .collect();
    app.edit(v, &changes);
}

/// Texts with more than this are only compared by lines.
const PARTS: usize = 64 << 10;

/// Finds the words that differ in changed lines, before and now.
fn parts(old: &Rope, new: &Rope, h: &Hunk) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let range = |r: &Rope, l: &Range<usize>| r.line_to_byte(l.start)..r.line_to_byte(l.end);
    let (a, b) = (range(old, &h.old), range(new, &h.new));
    if a.is_empty() || b.is_empty() || a.len().max(b.len()) > PARTS {
        return Default::default();
    }
    let (x, y) = (old.bytes(a.clone()), new.bytes(b.clone()));
    let (wx, wy) = (words(&x), words(&y));
    let keep = common(&wx.iter().map(|r| &x[r.clone()]).collect::<Vec<_>>(), &{
        wy.iter().map(|r| &y[r.clone()]).collect::<Vec<_>>()
    });
    let is_text = |w: &[u8]| !w.iter().all(u8::is_ascii_whitespace);
    // Without any word in common all of it is different, which the color of
    // the lines tells already.
    if !keep.iter().any(|(i, _)| is_text(&x[wx[*i].clone()])) {
        return Default::default();
    }
    let changed = |text: &[u8], words: &[Range<usize>], kept: Vec<usize>, first: usize| {
        let mut kept = kept.into_iter().peekable();
        let mut out: Vec<Range<usize>> = Vec::new();
        for (i, w) in words.iter().enumerate() {
            if kept.next_if_eq(&i).is_some() || !is_text(&text[w.clone()]) && text[w.clone()].contains(&b'\n')
            {
                continue;
            }
            match out.last_mut() {
                // Blanks between two changed words belong to them.
                Some(l) if text[l.end..w.start].iter().all(|b| *b == b' ') => l.end = w.end,
                _ => out.push(w.clone()),
            }
        }
        out.into_iter().map(|r| r.start + first..r.end + first).collect::<Vec<_>>()
    };
    let (i, j) = keep.into_iter().unzip();
    (changed(&x, &wx, i, a.start), changed(&y, &wy, j, b.start))
}

/// Words, blanks, and single other characters.
fn words(text: &[u8]) -> Vec<Range<usize>> {
    let kind = |b: u8| match b {
        b' ' | b'\t' => 1,
        b'_' | 0x80.. => 2,
        _ if b.is_ascii_alphanumeric() => 2,
        _ => 0,
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, b) in text.iter().enumerate() {
        match out.last_mut() {
            Some(w) if kind(*b) != 0 && kind(text[i - 1]) == kind(*b) => w.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// The longest list of words that are in both, in order.
fn common(a: &[&[u8]], b: &[&[u8]]) -> Vec<(usize, usize)> {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (m, n) = (a.len() - start, b.len() - start);
    let mut out: Vec<_> = (0..start).map(|i| (i, i)).collect();
    // The end has to do if there is much in between.
    if m * n > 1 << 20 {
        let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
        out.extend((0..end).rev().map(|i| (a.len() - 1 - i, b.len() - 1 - i)));
        return out;
    }
    let mut best = vec![0u32; (m + 1) * (n + 1)];
    let at = |i: usize, j: usize| i * (n + 1) + j;
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            best[at(i, j)] = match a[start + i] == b[start + j] {
                true => best[at(i + 1, j + 1)] + 1,
                false => best[at(i + 1, j)].max(best[at(i, j + 1)]),
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if a[start + i] == b[start + j] {
            out.push((start + i, start + j));
            (i, j) = (i + 1, j + 1);
        } else if best[at(i + 1, j)] >= best[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Are the changes at the cursors shown with their old lines? Nothing if there
/// are none.
pub fn is_shown(app: &App, v: ViewId) -> Option<bool> {
    let here = selected(app, v);
    let shown = app.view(v).changes();
    (!here.is_empty()).then(|| here.iter().all(|h| shown.iter().any(|s| s.hunk == *h)))
}

/// Shows or hides the old lines of the changes at the cursors. With `only`
/// those of all others are hidden.
pub fn toggle(app: &mut App, v: ViewId, args: &Value) {
    refresh(app, v);
    let only = args.get("prefer_hide").is_some_and(Value::truthy);
    let hide = is_shown(app, v);
    let mut wanted: Vec<Hunk> = app.view(v).changes().iter().map(|s| s.hunk.clone()).collect();
    if only {
        wanted.clear();
    } else if hide.is_none() {
        return app.status(app.window_of(v), "Nothing has changed here");
    }
    let here = selected(app, v);
    wanted.retain(|h| !here.contains(h));
    if hide == Some(false) {
        wanted.extend(here);
        wanted.sort_by_key(|h| h.new.start);
    }
    show(app, v, wanted);
}

fn show(app: &mut App, v: ViewId, hunks: Vec<Hunk>) {
    let of = state(app, v);
    let old = reference(app, v).cloned();
    let (view, b) = app.both(v);
    let new = old.map_or(vec![], |old| hunks.into_iter().map(|h| Shown::new(&old, &b.rope, h)).collect());
    view.set_changes(&b.rope, of, new);
    app.redraw = true;
}

/// What the shown changes depend on.
fn state(app: &App, v: ViewId) -> (u64, u64, u64) {
    let b = app.buffer(v);
    (b.change_count, b.reference().count, app.view(v).look())
}

/// Follows edits and other changes. Has to be called before the changes of a
/// view are drawn.
pub fn refresh(app: &mut App, v: ViewId) {
    let shown = app.view(v).changes();
    if shown.is_empty() || app.view(v).changes_of() == state(app, v) {
        return;
    }
    let before: Vec<Range<usize>> = shown.iter().map(|s| s.hunk.old.clone()).collect();
    let mut hunks = hunks(app, v);
    hunks.retain(|h| before.iter().any(|o| h.old.start <= o.end && o.start <= h.old.end));
    show(app, v, hunks);
}

/// The colors of the text from before.
pub fn highlighter(app: &mut App, v: ViewId) -> Option<&mut Highlighter> {
    let old = reference(app, v)?.clone();
    let (set, meta) = (app.prefs.syntaxes.clone(), app.prefs.metadata.clone());
    let b = app.buffer_mut(v);
    let of = b.reference().count;
    let syntax = b.syntax().to_owned();
    if !b.old_highlighter.as_ref().is_some_and(|(n, h)| *n == of && h.syntax == syntax) {
        b.old_highlighter = Some((of, Highlighter::new(set, meta, &syntax, &old)));
    }
    b.old_highlighter.as_mut().map(|(_, h)| h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_same_as_a_comparison_of_everything() {
        let mut seed = 3u64;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for round in 0..400 {
            let lines: String = (0..random(400)).map(|_| format!("{}\n", random(9))).collect();
            let old = Rope::from_vec(lines.into_bytes());
            let mut new = old.clone();
            for _ in 0..=random(4) {
                let at = random(new.len() + 1);
                let end = (at + random(3) * random(20)).min(new.len());
                new.replace(at..end, ["", "x", "\n", "1\n2\n", "7\n"][random(5)].as_bytes());
            }
            // Half of the time without shared memory.
            let new = if round % 2 == 0 { new } else { Rope::from_vec(new.bytes(0..new.len())) };
            let all = |r: &Rope| line_hashes(r, 0..r.len());
            let mut want = Vec::new();
            compare(&all(&old), &all(&new), 0, 0, &mut want);
            assert_eq!(diff(&old, &new), want, "round {round}");
            let (a, b) = old.common(&new);
            assert!(a + b <= old.len().min(new.len()));
            assert_eq!(old.bytes(0..a), new.bytes(0..a));
            assert_eq!(old.bytes(old.len() - b..old.len()), new.bytes(new.len() - b..new.len()));
        }
    }
}
