//! Persistent AVL tree of text leaves.

use crate::metrics::{Metrics, count_chars, count_newlines, is_char_start, nth_char};
use crate::source::FileSource;
use memchr::{memchr, memrchr};
use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;

/// Leaves created from an in-memory file.
const LOAD_LEAF: usize = 16 * 1024;
/// Neighbouring in-memory leaves are merged while they stay below this size.
const MERGE_LEAF: usize = 1024;
/// Text up to this size is looked through without the tree.
const NEAR: usize = 64 * 1024;

/// One replacement, in coordinates of the text just before it was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
}

impl Edit {
    pub fn inverse(self) -> Edit {
        Edit { start: self.start, old_end: self.new_end, new_end: self.old_end }
    }

    /// Moves a position across the edit. Positions inside the replaced text
    /// collapse to its end when `after`, to its start otherwise.
    pub fn map(self, pos: usize, after: bool) -> usize {
        if pos < self.start || (pos == self.start && !after) {
            pos
        } else if pos >= self.old_end {
            pos - self.old_end + self.new_end
        } else if after {
            self.new_end
        } else {
            self.start
        }
    }
}

#[derive(Clone)]
pub(crate) enum Data {
    Mem(Arc<Vec<u8>>),
    File(Arc<FileSource>),
}

#[derive(Clone)]
pub(crate) struct Leaf {
    pub data: Data,
    pub start: usize,
    pub m: Metrics,
}

impl Leaf {
    fn mem(text: Vec<u8>) -> Leaf {
        let m = Metrics::of(&text);
        Leaf { data: Data::Mem(Arc::new(text)), start: 0, m }
    }

    fn visit(&self, range: Range<usize>, f: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        match &self.data {
            Data::Mem(b) => f(&b[self.start + range.start..self.start + range.end]),
            Data::File(s) => s.with_range(self.start + range.start, range.len(), f),
        }
    }

    fn mem_bytes(&self) -> Option<&[u8]> {
        match &self.data {
            Data::Mem(b) => Some(&b[self.start..self.start + self.m.bytes]),
            Data::File(_) => None,
        }
    }

    fn part(&self, range: Range<usize>) -> Leaf {
        let mut m = Metrics::default();
        self.visit(range.clone(), &mut |b| {
            m = m + Metrics::of(b);
            true
        });
        // A vanished file still has to account for every byte.
        m.bytes = range.len();
        Leaf { data: self.data.clone(), start: self.start + range.start, m }
    }

    /// Both sides of a place. Only the shorter one is read, as a leaf of a file is
    /// long, and may be cut thousands of times.
    fn cut(&self, at: usize) -> (Leaf, Leaf) {
        let (head, tail) = (0..at, at..self.m.bytes);
        if self.m.unindexed > 0 {
            return (self.part(head), self.part(tail));
        }
        let rest = |known: &Leaf, start| Leaf { data: self.data.clone(), start, m: self.m - known.m };
        if head.len() <= tail.len() {
            let head = self.part(head);
            let tail = rest(&head, self.start + at);
            (head, tail)
        } else {
            let tail = self.part(tail);
            (rest(&tail, self.start), tail)
        }
    }
}

struct Node {
    left: Tree,
    right: Tree,
    height: u8,
    leaf: Leaf,
    m: Metrics,
}

type Tree = Option<Arc<Node>>;

fn height(t: &Tree) -> u8 {
    t.as_ref().map_or(0, |n| n.height)
}

fn metrics(t: &Tree) -> Metrics {
    t.as_ref().map_or(Metrics::default(), |n| n.m)
}

fn node(left: Tree, leaf: Leaf, right: Tree) -> Tree {
    let height = height(&left).max(height(&right)) + 1;
    let m = metrics(&left) + leaf.m + metrics(&right);
    Some(Arc::new(Node { left, right, height, leaf, m }))
}

fn rotate_left(left: Tree, leaf: Leaf, right: &Node) -> Tree {
    node(node(left, leaf, right.left.clone()), right.leaf.clone(), right.right.clone())
}

fn rotate_right(left: &Node, leaf: Leaf, right: Tree) -> Tree {
    node(left.left.clone(), left.leaf.clone(), node(left.right.clone(), leaf, right))
}

fn balance(left: Tree, leaf: Leaf, right: Tree) -> Tree {
    let (hl, hr) = (height(&left), height(&right));
    if hl > hr + 1 {
        let l = left.as_ref().unwrap();
        if height(&l.left) >= height(&l.right) {
            rotate_right(l, leaf, right)
        } else {
            let lr = l.right.as_ref().unwrap();
            let new_left = rotate_left(l.left.clone(), l.leaf.clone(), lr);
            rotate_right(new_left.as_ref().unwrap(), leaf, right)
        }
    } else if hr > hl + 1 {
        let r = right.as_ref().unwrap();
        if height(&r.right) >= height(&r.left) {
            rotate_left(left, leaf, r)
        } else {
            let rl = r.left.as_ref().unwrap();
            let new_right = rotate_right(rl, r.leaf.clone(), r.right.clone());
            rotate_left(left, leaf, new_right.as_ref().unwrap())
        }
    } else {
        node(left, leaf, right)
    }
}

/// Joins two trees of any height around a middle leaf.
fn join(left: Tree, leaf: Leaf, right: Tree) -> Tree {
    let (hl, hr) = (height(&left), height(&right));
    if hl > hr + 1 {
        let l = left.as_ref().unwrap();
        balance(l.left.clone(), l.leaf.clone(), join(l.right.clone(), leaf, right))
    } else if hr > hl + 1 {
        let r = right.as_ref().unwrap();
        balance(join(left, leaf, r.left.clone()), r.leaf.clone(), r.right.clone())
    } else {
        node(left, leaf, right)
    }
}

fn pop_last(t: &Node) -> (Tree, Leaf) {
    match &t.right {
        None => (t.left.clone(), t.leaf.clone()),
        Some(r) => {
            let (rest, last) = pop_last(r);
            (join(t.left.clone(), t.leaf.clone(), rest), last)
        }
    }
}

fn pop_first(t: &Node) -> (Leaf, Tree) {
    match &t.left {
        None => (t.leaf.clone(), t.right.clone()),
        Some(l) => {
            let (first, rest) = pop_first(l);
            (first, join(rest, t.leaf.clone(), t.right.clone()))
        }
    }
}

/// Concatenates two trees, merging small leaves at the seam.
fn concat(left: Tree, right: Tree) -> Tree {
    let (Some(l), Some(r)) = (&left, &right) else { return left.or(right) };
    let (lrest, last) = pop_last(l);
    let (first, rrest) = pop_first(r);
    if let (Some(a), Some(b)) = (last.mem_bytes(), first.mem_bytes())
        && a.len() + b.len() <= MERGE_LEAF
    {
        let mut text = Vec::with_capacity(a.len() + b.len());
        text.extend_from_slice(a);
        text.extend_from_slice(b);
        return join(lrest, Leaf::mem(text), rrest);
    }
    join(lrest, last, right)
}

fn split(t: &Tree, at: usize) -> (Tree, Tree) {
    let Some(n) = t else { return (None, None) };
    let lb = metrics(&n.left).bytes;
    let end = lb + n.leaf.m.bytes;
    if at <= lb {
        let (a, b) = split(&n.left, at);
        (a, join(b, n.leaf.clone(), n.right.clone()))
    } else if at >= end {
        let (a, b) = split(&n.right, at - end);
        (join(n.left.clone(), n.leaf.clone(), a), b)
    } else {
        let (head, tail) = n.leaf.cut(at - lb);
        (join(n.left.clone(), head, None), join(None, tail, n.right.clone()))
    }
}

fn build(leaves: &[Leaf]) -> Tree {
    if leaves.is_empty() {
        return None;
    }
    let mid = leaves.len() / 2;
    node(build(&leaves[..mid]), leaves[mid].clone(), build(&leaves[mid + 1..]))
}

/// The text of a buffer. Cloning is O(1) and gives an immutable snapshot.
#[derive(Clone, Default)]
pub struct Rope {
    root: Tree,
}

impl Rope {
    pub fn new() -> Rope {
        Rope::default()
    }

    pub fn from_vec(text: Vec<u8>) -> Rope {
        let len = text.len();
        let text = Arc::new(text);
        let mut leaves = Vec::with_capacity(len / LOAD_LEAF + 1);
        let mut start = 0;
        while start < len {
            let mut end = (start + LOAD_LEAF).min(len);
            while end < len && !is_char_start(text[end]) {
                end += 1;
            }
            let m = Metrics::of(&text[start..end]);
            leaves.push(Leaf { data: Data::Mem(text.clone()), start, m });
            start = end;
        }
        Rope { root: build(&leaves) }
    }

    /// Creates a rope over a file without reading it. Line and character
    /// counts are estimates until [`Rope::index_leaf`] was applied everywhere.
    pub fn from_file(source: Arc<FileSource>) -> Rope {
        let mut sample = vec![0; source.len().min(256 * 1024)];
        source.read_uncached(0, &mut sample);
        let avg = sample.len() / (crate::metrics::count_newlines(&sample) + 1);
        let block = source.block_size();
        let leaves: Vec<Leaf> = (0..source.len().div_ceil(block))
            .map(|i| {
                let start = i * block;
                let bytes = block.min(source.len() - start);
                Leaf { data: Data::File(source.clone()), start, m: Metrics::estimate(bytes, avg) }
            })
            .collect();
        Rope { root: build(&leaves) }
    }

    pub fn metrics(&self) -> Metrics {
        metrics(&self.root)
    }

    pub fn len(&self) -> usize {
        self.metrics().bytes
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    pub fn char_len(&self) -> usize {
        self.metrics().chars
    }

    /// Number of lines; an empty buffer has one.
    pub fn line_count(&self) -> usize {
        self.metrics().newlines + 1
    }

    /// Whether line and character counts are exact.
    pub fn is_indexed(&self) -> bool {
        self.metrics().unindexed == 0
    }

    /// True when both ropes share the same tree.
    pub fn same(&self, other: &Rope) -> bool {
        match (&self.root, &other.root) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// How many bytes are the same at the start and, not counting those, at
    /// the end. Ropes that come from each other are compared quickly, as they
    /// share most of their text. Text on the disk counts as different.
    pub fn common(&self, other: &Rope) -> (usize, usize) {
        fn mem(r: &Rope, at: usize) -> Option<(usize, &[u8])> {
            let (base, leaf) = r.leaf_at(at)?;
            Some((at - base, leaf.mem_bytes()?))
        }
        let (a_len, b_len) = (self.len(), other.len());
        let short = a_len.min(b_len);
        let mut start = 0;
        while let (Some((i, a)), Some((j, b))) = (mem(self, start), mem(other, start)) {
            let (a, b) = (&a[i..], &b[j..]);
            let n = a.len().min(b.len());
            if a.as_ptr() != b.as_ptr() && a[..n] != b[..n] {
                start += a.iter().zip(b).take_while(|(x, y)| x == y).count();
                break;
            }
            start += n;
        }
        let (mut end, most) = (0, short - start);
        while end < most {
            let (Some((i, a)), Some((j, b))) = (mem(self, a_len - end - 1), mem(other, b_len - end - 1))
            else {
                break;
            };
            let (a, b) = (&a[..=i], &b[..=j]);
            let n = a.len().min(b.len()).min(most - end);
            let (a, b) = (&a[a.len() - n..], &b[b.len() - n..]);
            if a.as_ptr() != b.as_ptr() && a != b {
                end += a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
                break;
            }
            end += n;
        }
        (start, end)
    }

    pub fn replace(&mut self, range: Range<usize>, text: &[u8]) -> Edit {
        let len = self.len();
        let start = range.start.min(len);
        let end = range.end.clamp(start, len);
        let (left, rest) = split(&self.root, start);
        let (_, right) = split(&rest, end - start);
        let middle = Rope::from_vec(text.to_vec()).root;
        self.root = concat(concat(left, middle), right);
        Edit { start, old_end: end, new_end: start + text.len() }
    }

    /// Calls `f` with consecutive slices of `range` until it returns `false`.
    pub fn visit(&self, range: Range<usize>, f: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        fn go(t: &Tree, range: Range<usize>, f: &mut dyn FnMut(&[u8]) -> bool) -> bool {
            let Some(n) = t else { return true };
            if range.is_empty() {
                return true;
            }
            let lb = metrics(&n.left).bytes;
            let le = lb + n.leaf.m.bytes;
            (range.start >= lb || go(&n.left, range.start..range.end.min(lb), f))
                && (range.start >= le
                    || range.end <= lb
                    || n.leaf.visit(range.start.max(lb) - lb..range.end.min(le) - lb, f))
                && (range.end <= le || go(&n.right, range.start.max(le) - le..range.end - le, f))
        }
        let end = range.end.min(self.len());
        go(&self.root, range.start.min(end)..end, f)
    }

    /// Leaf containing byte `at` and the offset of its first byte.
    pub(crate) fn leaf_at(&self, mut at: usize) -> Option<(usize, &Leaf)> {
        let mut t = self.root.as_ref()?;
        let mut base = 0;
        loop {
            let lb = metrics(&t.left).bytes;
            if at < lb {
                t = t.left.as_ref()?;
            } else if at < lb + t.leaf.m.bytes {
                return Some((base + lb, &t.leaf));
            } else {
                at -= lb + t.leaf.m.bytes;
                base += lb + t.leaf.m.bytes;
                t = t.right.as_ref()?;
            }
        }
    }

    pub fn read_into(&self, range: Range<usize>, out: &mut Vec<u8>) {
        self.visit(range, &mut |b| {
            out.extend_from_slice(b);
            true
        });
    }

    pub fn bytes(&self, range: Range<usize>) -> Vec<u8> {
        let mut out = Vec::with_capacity(range.len().min(self.len()));
        self.read_into(range, &mut out);
        out
    }

    pub fn text(&self, range: Range<usize>) -> String {
        match String::from_utf8(self.bytes(range)) {
            Ok(s) => s,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        }
    }

    /// Text in which every byte keeps its position: invalid bytes are
    /// replaced by a single `?`.
    pub fn text_lossless(&self, range: Range<usize>) -> String {
        let mut bytes = self.bytes(range);
        let mut from = 0;
        while let Err(e) = std::str::from_utf8(&bytes[from..]) {
            let bad = from + e.valid_up_to();
            bytes[bad] = b'?';
            from = bad;
        }
        String::from_utf8(bytes).expect("all invalid bytes were replaced")
    }

    pub fn byte_at(&self, at: usize) -> Option<u8> {
        let (base, leaf) = self.leaf_at(at)?;
        let mut out = None;
        leaf.visit(at - base..at - base + 1, &mut |b| {
            out = b.first().copied();
            false
        });
        out
    }

    pub fn char_at(&self, at: usize) -> Option<char> {
        let mut buf = [0u8; 4];
        let mut n = 0;
        self.visit(at..at + 4, &mut |b| {
            buf[n..n + b.len()].copy_from_slice(b);
            n += b.len();
            true
        });
        decode_first(&buf[..n])
    }

    pub fn char_before(&self, at: usize) -> Option<char> {
        (at > 0).then(|| self.char_at(self.prev_char(at)))?
    }

    /// Start of the character before `at`.
    pub fn prev_char(&self, at: usize) -> usize {
        let start = at.saturating_sub(4);
        let bytes = self.bytes(start..at);
        bytes.iter().rposition(|&b| is_char_start(b)).map_or(at.saturating_sub(1), |i| start + i)
    }

    /// End of the character starting at `at`.
    pub fn next_char(&self, at: usize) -> usize {
        let len = self.len();
        if at >= len {
            return len;
        }
        let bytes = self.bytes(at + 1..(at + 4).min(len));
        at + 1 + bytes.iter().take_while(|&&b| !is_char_start(b)).count()
    }

    /// Moves `at` back onto a character boundary.
    pub fn floor_char(&self, at: usize) -> usize {
        let at = at.min(self.len());
        match self.byte_at(at) {
            Some(b) if !is_char_start(b) => self.prev_char(at),
            _ => at,
        }
    }

    /// Descends to the leaf holding the `n`-th unit of a metric.
    fn seek(
        &self,
        mut n: usize,
        of: fn(&Metrics) -> usize,
        find: fn(&Leaf, usize) -> Option<usize>,
    ) -> usize {
        let mut t = self.root.as_ref();
        let mut base = 0;
        while let Some(node) = t {
            let lm = metrics(&node.left);
            if n < of(&lm) {
                t = node.left.as_ref();
                continue;
            }
            n -= of(&lm);
            base += lm.bytes;
            if n < of(&node.leaf.m) {
                // Only an estimate can be wrong; fall through to the leaf end.
                return base + find(&node.leaf, n).unwrap_or(node.leaf.m.bytes);
            }
            n -= of(&node.leaf.m);
            base += node.leaf.m.bytes;
            t = node.right.as_ref();
        }
        base
    }

    /// Byte offset where a (0-based) line starts; the end of the text for
    /// lines past the last one.
    pub fn line_to_byte(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        self.seek(
            line - 1,
            |m| m.newlines,
            |leaf, n| {
                let mut left = n;
                let mut pos = 0;
                let mut found = None;
                leaf.visit(0..leaf.m.bytes, &mut |b| {
                    let count = crate::metrics::count_newlines(b);
                    if left < count {
                        found = memchr::memchr_iter(b'\n', b).nth(left).map(|i| pos + i + 1);
                        return false;
                    }
                    left -= count;
                    pos += b.len();
                    true
                });
                found
            },
        )
    }

    pub fn char_to_byte(&self, ch: usize) -> usize {
        self.seek(
            ch,
            |m| m.chars,
            |leaf, n| {
                let mut left = n;
                let mut pos = 0;
                let mut found = None;
                leaf.visit(0..leaf.m.bytes, &mut |b| {
                    let count = crate::metrics::count_chars(b);
                    if left < count {
                        found = Some(pos + nth_char(b, left));
                        return false;
                    }
                    left -= count;
                    pos += b.len();
                    true
                });
                found
            },
        )
    }

    /// Metrics of the text before `at`.
    pub fn measure(&self, at: usize) -> Metrics {
        let mut at = at.min(self.len());
        let mut acc = Metrics::default();
        let mut t = self.root.as_ref();
        while let Some(n) = t {
            let lm = metrics(&n.left);
            if at < lm.bytes {
                t = n.left.as_ref();
                continue;
            }
            acc = acc + lm;
            at -= lm.bytes;
            if at < n.leaf.m.bytes {
                n.leaf.visit(0..at, &mut |b| {
                    acc = acc + Metrics::of(b);
                    true
                });
                break;
            }
            acc = acc + n.leaf.m;
            at -= n.leaf.m.bytes;
            t = n.right.as_ref();
        }
        acc
    }

    pub fn byte_to_line(&self, at: usize) -> usize {
        self.measure(at).newlines
    }

    pub fn byte_to_char(&self, at: usize) -> usize {
        self.measure(at).chars
    }

    /// Range of a line without its line break.
    pub fn line_range(&self, line: usize) -> Range<usize> {
        let start = self.line_to_byte(line);
        start..self.line_end(start)
    }

    /// Start of the line containing `at`, found by scanning, so it is exact
    /// even while the rope is not indexed.
    pub fn line_start(&self, at: usize) -> usize {
        self.rfind_byte(b'\n', at).map_or(0, |i| i + 1)
    }

    /// Offset of the line break ending the line that contains `at`.
    pub fn line_end(&self, at: usize) -> usize {
        self.find_byte(b'\n', at).unwrap_or(self.len())
    }

    /// First occurrence of `byte` from `from` on. Parts without line breaks are
    /// passed over when looking for one, as a line may be as long as the text.
    pub fn find_byte(&self, byte: u8, from: usize) -> Option<usize> {
        fn go(t: &Tree, byte: u8, from: usize) -> Option<usize> {
            let n = t.as_ref()?;
            if from >= n.m.bytes || n.m.lacks(byte) {
                return None;
            }
            let start = metrics(&n.left).bytes;
            let end = start + n.leaf.m.bytes;
            if from < start
                && let Some(i) = go(&n.left, byte, from)
            {
                return Some(i);
            }
            if from < end && !n.leaf.m.lacks(byte) {
                let mut pos = from.max(start);
                let mut found = None;
                n.leaf.visit(pos - start..n.leaf.m.bytes, &mut |b| {
                    found = memchr(byte, b).map(|i| pos + i);
                    pos += b.len();
                    found.is_none()
                });
                if found.is_some() {
                    return found;
                }
            }
            go(&n.right, byte, from.saturating_sub(end)).map(|i| end + i)
        }
        go(&self.root, byte, from)
    }

    /// Last occurrence of `byte` before `to`.
    pub fn rfind_byte(&self, byte: u8, to: usize) -> Option<usize> {
        fn go(t: &Tree, byte: u8, to: usize) -> Option<usize> {
            let n = t.as_ref()?;
            if to == 0 || n.m.lacks(byte) {
                return None;
            }
            let start = metrics(&n.left).bytes;
            let end = start + n.leaf.m.bytes;
            if to > end
                && let Some(i) = go(&n.right, byte, to - end)
            {
                return Some(end + i);
            }
            if to > start && !n.leaf.m.lacks(byte) {
                // Walk large disk leaves in small steps from the back.
                let mut to = to.min(end) - start;
                while to > 0 {
                    let from = to.saturating_sub(4096);
                    let mut pos = from;
                    let mut found = None;
                    n.leaf.visit(from..to, &mut |b| {
                        found = memrchr(byte, b).map(|i| pos + i).or(found);
                        pos += b.len();
                        true
                    });
                    if let Some(i) = found {
                        return Some(start + i);
                    }
                    to = from;
                }
            }
            go(&n.left, byte, to)
        }
        go(&self.root, byte, to)
    }

    /// First leaf at or after byte `from` whose counts are estimates, as
    /// `(leaf offset in the rope, file offset, length)`.
    pub fn next_unindexed(&self, from: usize) -> Option<(usize, usize, usize)> {
        fn go(t: &Tree, base: usize, from: usize) -> Option<(usize, usize, usize)> {
            let n = t.as_ref()?;
            if n.m.unindexed == 0 || base + n.m.bytes <= from {
                return None;
            }
            let start = base + metrics(&n.left).bytes;
            let end = start + n.leaf.m.bytes;
            go(&n.left, base, from)
                .or_else(|| {
                    (n.leaf.m.unindexed > 0 && start >= from).then_some((start, n.leaf.start, n.leaf.m.bytes))
                })
                .or_else(|| go(&n.right, end, from))
        }
        go(&self.root, 0, from)
    }

    /// Replaces the estimates of untouched disk leaves with measured values.
    /// `index` maps the file offset of a leaf to its metrics.
    pub fn apply_index(&mut self, index: &std::collections::HashMap<usize, Metrics>) {
        fn go(t: &Tree, index: &std::collections::HashMap<usize, Metrics>) -> Tree {
            let n = t.as_ref()?;
            if n.m.unindexed == 0 {
                return t.clone();
            }
            let mut leaf = n.leaf.clone();
            if leaf.m.unindexed > 0
                && let Some(m) = index.get(&leaf.start)
                && m.bytes == leaf.m.bytes
            {
                leaf.m = *m;
            }
            node(go(&n.left, index), leaf, go(&n.right, index))
        }
        self.root = go(&self.root, index);
    }

    pub(crate) fn for_each_leaf(&self, f: &mut dyn FnMut(&Leaf)) {
        fn go(t: &Tree, f: &mut dyn FnMut(&Leaf)) {
            if let Some(n) = t {
                go(&n.left, f);
                f(&n.leaf);
                go(&n.right, f);
            }
        }
        go(&self.root, f);
    }

    #[cfg(test)]
    pub(crate) fn check(&self) {
        fn go(t: &Tree) {
            if let Some(n) = t {
                go(&n.left);
                go(&n.right);
                assert!(height(&n.left).abs_diff(height(&n.right)) <= 1, "unbalanced");
                assert_eq!(n.m, metrics(&n.left) + n.leaf.m + metrics(&n.right));
                assert!(n.leaf.m.bytes > 0, "empty leaf");
            }
        }
        go(&self.root);
    }
}

/// Turns bytes into characters and back, or into lines. Quick for many
/// positions if each is just behind the last one.
pub struct Places<'a> {
    rope: &'a Rope,
    last: Cell<(usize, usize)>,
    last_line: Cell<(usize, usize)>,
}

impl Places<'_> {
    pub fn new(rope: &Rope) -> Places<'_> {
        Places { rope, last: Cell::default(), last_line: Cell::default() }
    }

    #[inline(never)]
    pub fn byte(&self, ch: usize) -> usize {
        let (last_byte, last_char) = self.last.get();
        let mut left = ch.wrapping_sub(last_char);
        let mut at = last_byte;
        if left < NEAR {
            self.rope.visit(at..self.rope.len(), &mut |b| {
                let n = nth_char(b, left);
                at += n;
                left -= if n < b.len() { left } else { count_chars(b) };
                n == b.len()
            });
        } else {
            at = self.rope.char_to_byte(ch.min(self.rope.char_len()));
        }
        self.last.set((at, ch.min(self.rope.char_len())));
        at
    }

    #[inline(never)]
    pub fn char(&self, at: usize) -> usize {
        let (last_byte, mut ch) = self.last.get();
        if at >= last_byte && at - last_byte < NEAR {
            self.rope.visit(last_byte..at, &mut |b| {
                ch += count_chars(b);
                true
            });
        } else {
            ch = self.rope.byte_to_char(at);
        }
        self.last.set((at.min(self.rope.len()), ch));
        ch
    }

    #[inline(never)]
    pub fn line(&self, at: usize) -> usize {
        let (last_byte, mut line) = self.last_line.get();
        if at >= last_byte && at - last_byte < NEAR {
            self.rope.visit(last_byte..at, &mut |b| {
                line += count_newlines(b);
                true
            });
        } else {
            line = self.rope.byte_to_line(at);
        }
        self.last_line.set((at.min(self.rope.len()), line));
        line
    }
}

impl From<&str> for Rope {
    fn from(s: &str) -> Rope {
        Rope::from_vec(s.as_bytes().to_vec())
    }
}

impl std::fmt::Debug for Rope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rope({} bytes, {} lines)", self.len(), self.line_count())
    }
}

/// Decodes one character; invalid bytes become U+FFFD.
pub fn decode_first(bytes: &[u8]) -> Option<char> {
    let b = *bytes.first()?;
    if b < 0x80 {
        return Some(b as char);
    }
    let n = match b {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return Some('\u{FFFD}'),
    };
    let s = bytes.get(..n).and_then(|s| std::str::from_utf8(s).ok());
    Some(s.and_then(|s| s.chars().next()).unwrap_or('\u{FFFD}'))
}
