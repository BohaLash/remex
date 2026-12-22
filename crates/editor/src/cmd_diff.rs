//! Changes since the file was read or saved, shown in the gutter.

use crate::app::App;
use crate::region::Region;
use crate::view::ViewId;
use remex_text::Rope;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

/// Lines that differ: `old` in the reference, `new` in the buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// Larger texts are not compared.
const MAX: usize = 4 << 20;

fn line_hashes(rope: &Rope) -> Vec<u64> {
    let text = rope.bytes(0..rope.len());
    text.split(|b| *b == b'\n')
        .map(|l| {
            let mut h = DefaultHasher::new();
            l.hash(&mut h);
            h.finish()
        })
        .collect()
}

pub fn diff(old: &Rope, new: &Rope) -> Vec<Hunk> {
    if old.same(new) || old.len() > MAX || new.len() > MAX {
        return vec![];
    }
    let (a, b) = (line_hashes(old), line_hashes(new));
    let mut out = Vec::new();
    compare(&a, &b, 0, 0, &mut out);
    out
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

pub fn hunks(app: &App, v: ViewId) -> Vec<Hunk> {
    let b = app.buffer(v);
    b.reference.as_ref().map_or(vec![], |r| diff(r, &b.rope))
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

/// Restores the text of the changes at the cursors.
pub fn revert(app: &mut App, v: ViewId) {
    let Some(old) = app.buffer(v).reference.clone() else { return };
    let rope = app.rope(v);
    let lines: Vec<usize> = app.view(v).selection.iter().map(|r| rope.byte_to_line(r.b)).collect();
    let range = |rope: &Rope, l: &Range<usize>| rope.line_to_byte(l.start)..rope.line_to_byte(l.end);
    let changes: Vec<(Range<usize>, Vec<u8>)> = hunks(app, v)
        .into_iter()
        .filter(|h| lines.iter().any(|l| h.new.contains(l) || h.new.start == *l))
        .map(|h| (range(&rope, &h.new), old.bytes(range(&old, &h.old))))
        .collect();
    app.edit(v, &changes);
}
