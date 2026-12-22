//! Cursors and selected ranges.

use std::ops::Range;

/// A range of text with a direction: `b` is where the cursor is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Region {
    pub a: usize,
    pub b: usize,
    /// Column to return to when moving through shorter lines, in pixels.
    pub x: Option<f32>,
}

impl Region {
    pub fn new(a: usize, b: usize) -> Region {
        Region { a, b, x: None }
    }

    pub fn caret(at: usize) -> Region {
        Region::new(at, at)
    }

    pub fn begin(&self) -> usize {
        self.a.min(self.b)
    }

    pub fn end(&self) -> usize {
        self.a.max(self.b)
    }

    pub fn len(&self) -> usize {
        self.a.abs_diff(self.b)
    }

    pub fn is_empty(&self) -> bool {
        self.a == self.b
    }

    pub fn range(&self) -> Range<usize> {
        self.begin()..self.end()
    }

    pub fn contains(&self, at: usize) -> bool {
        self.begin() <= at && at <= self.end()
    }

    pub fn intersects(&self, r: &Range<usize>) -> bool {
        self.begin() < r.end && r.start < self.end()
    }

    /// The same direction with new bounds.
    pub fn with_range(&self, r: Range<usize>) -> Region {
        if self.a <= self.b { Region::new(r.start, r.end) } else { Region::new(r.end, r.start) }
    }

    pub fn cover(&self, other: &Region) -> Region {
        self.with_range(self.begin().min(other.begin())..self.end().max(other.end()))
    }
}

/// Sorted, non-overlapping regions. Never empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection(Vec<Region>);

impl Default for Selection {
    fn default() -> Selection {
        Selection(vec![Region::default()])
    }
}

impl std::ops::Deref for Selection {
    type Target = [Region];
    fn deref(&self) -> &[Region] {
        &self.0
    }
}

impl Selection {
    pub fn new(mut regions: Vec<Region>) -> Selection {
        if regions.is_empty() {
            regions.push(Region::default());
        }
        regions.sort_by_key(|r| (r.begin(), r.end()));
        let mut out: Vec<Region> = Vec::with_capacity(regions.len());
        for r in regions {
            match out.last_mut() {
                // Touching regions stay apart unless one is a caret.
                Some(last)
                    if r.begin() < last.end()
                        || (r.begin() == last.end() && (r.is_empty() || last.is_empty())) =>
                {
                    let merged = if last.is_empty() { r.cover(last) } else { last.cover(&r) };
                    *last = if *last == r || r.is_empty() { Region { x: last.x, ..merged } } else { merged };
                }
                _ => out.push(r),
            }
        }
        Selection(out)
    }

    pub fn single(r: Region) -> Selection {
        Selection(vec![r])
    }

    pub fn first(&self) -> Region {
        self.0[0]
    }

    pub fn last(&self) -> Region {
        self.0[self.0.len() - 1]
    }

    pub fn has_text(&self) -> bool {
        self.0.iter().any(|r| !r.is_empty())
    }

    pub fn map(&self, f: impl FnMut(&Region) -> Region) -> Selection {
        Selection::new(self.0.iter().map(f).collect())
    }
}
