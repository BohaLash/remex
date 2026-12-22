//! Streaming literal search and background indexing.

use crate::metrics::Metrics;
use crate::rope::Rope;
use crate::source::FileSource;
use memchr::memmem;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// How much text is searched at once.
const WINDOW: usize = 1 << 20;

/// A literal needle, optionally matched without regard to ASCII case.
pub struct Literal {
    needle: Vec<u8>,
    ignore_case: bool,
}

impl Literal {
    pub fn new(needle: &str, ignore_case: bool) -> Literal {
        let ignore_case = ignore_case && needle.bytes().any(|b| b.is_ascii_alphabetic());
        let needle = if ignore_case { needle.to_ascii_lowercase() } else { needle.to_owned() };
        Literal { needle: needle.into_bytes(), ignore_case }
    }

    pub fn len(&self) -> usize {
        self.needle.len()
    }

    pub fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    /// Calls `f` with the offset of each non-overlapping match in `range`
    /// until it returns `false`.
    pub fn find_iter(&self, rope: &Rope, range: Range<usize>, f: &mut dyn FnMut(usize) -> bool) {
        if self.needle.is_empty() {
            return;
        }
        let finder = memmem::Finder::new(&self.needle);
        let end = range.end.min(rope.len());
        // Windows overlap by one byte less than the needle so that matches
        // crossing a border are seen exactly once.
        let overlap = self.needle.len() - 1;
        let mut start = range.start;
        let mut buf = Vec::new();
        let mut resume = range.start;
        while start < end {
            let stop = (start + WINDOW + overlap).min(end);
            buf.clear();
            rope.read_into(start..stop, &mut buf);
            if self.ignore_case {
                buf.make_ascii_lowercase();
            }
            let mut from = resume.saturating_sub(start).min(buf.len());
            while let Some(i) = finder.find(&buf[from..]) {
                let at = start + from + i;
                if !f(at) {
                    return;
                }
                from += i + self.needle.len();
                resume = start + from;
            }
            if stop == end {
                break;
            }
            start += WINDOW;
        }
    }

    pub fn find(&self, rope: &Rope, range: Range<usize>) -> Option<usize> {
        let mut found = None;
        self.find_iter(rope, range, &mut |at| {
            found = Some(at);
            false
        });
        found
    }

    /// Last match that lies completely inside `range`.
    pub fn rfind(&self, rope: &Rope, range: Range<usize>) -> Option<usize> {
        let mut end = range.end.min(rope.len());
        let overlap = self.needle.len().checked_sub(1)?;
        while end > range.start {
            let start = end.saturating_sub(WINDOW + overlap).max(range.start);
            let mut last = None;
            self.find_iter(rope, start..end, &mut |at| {
                last = Some(at);
                true
            });
            if last.is_some() {
                return last;
            }
            if start == range.start {
                break;
            }
            end = start + overlap;
        }
        None
    }
}

/// Measures the disk leaves of a freshly opened file on several threads.
///
/// `report` is called with batches of results keyed by file offset, ready for
/// [`Rope::apply_index`]. Setting `cancel` stops the scan early.
pub fn index_file(
    source: &Arc<FileSource>,
    cancel: &AtomicBool,
    report: &(dyn Fn(HashMap<usize, Metrics>) + Sync),
) {
    let block = source.block_size();
    let blocks = source.len().div_ceil(block);
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
    const BATCH: usize = 256;
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut buf = vec![0; block];
                loop {
                    let first = next.fetch_add(BATCH, Ordering::Relaxed);
                    if first >= blocks {
                        return;
                    }
                    let mut out = HashMap::with_capacity(BATCH);
                    for i in first..(first + BATCH).min(blocks) {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let start = i * block;
                        let len = block.min(source.len() - start);
                        source.read_uncached(start, &mut buf[..len]);
                        out.insert(start, Metrics::of(&buf[..len]));
                    }
                    report(out);
                }
            });
        }
    });
}
