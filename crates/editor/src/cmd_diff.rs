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

pub fn hunks(app: &App, v: ViewId) -> Vec<Hunk> {
    let b = app.buffer(v);
    b.reference.as_ref().map_or(vec![], |r| diff(r, &b.rope))
}

/// The same, or nothing if it would take long.
pub fn quick_hunks(app: &App, v: ViewId) -> Option<Vec<Hunk>> {
    let b = app.buffer(v);
    b.reference.as_ref().map_or(Some(vec![]), |r| diff_within(r, &b.rope, QUICK))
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
