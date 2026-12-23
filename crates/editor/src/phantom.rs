//! HTML of plugins between the lines of a view or inside of them.

use crate::app::App;
use crate::region::Region;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In the line, before the start of the region.
    Inline,
    /// Below the line, starting at the column of the region.
    Below,
    /// Below the line, as wide as the view.
    Block,
}

impl Place {
    pub fn new(n: i64) -> Place {
        match n {
            1 => Place::Below,
            2 => Place::Block,
            _ => Place::Inline,
        }
    }
}

/// Gets the phantom and the link in it that was clicked.
pub type Navigate = Rc<dyn Fn(&mut App, u64, &str)>;

#[derive(Clone)]
pub struct Phantom {
    pub id: u64,
    /// Those of a plugin share a key.
    pub key: Rc<str>,
    pub region: Region,
    pub html: Rc<str>,
    pub place: Place,
    pub on_navigate: Option<Navigate>,
    /// Known once it was laid out. Until then it takes no space.
    pub size: Option<(f32, f32)>,
    /// The row it is below, and how far.
    pub under: Option<(usize, f32)>,
}

/// Space below some of the rows.
#[derive(Debug, Default)]
pub struct Gaps {
    /// Rows, with the height of all gaps up to and including theirs.
    list: Vec<(usize, f64)>,
    /// Space above the first row.
    top: f64,
}

impl Gaps {
    pub fn clear(&mut self) {
        self.list.clear();
        self.top = 0.0;
    }

    /// Makes room above all rows, before any is made below them.
    pub fn add_top(&mut self, height: f64) {
        self.top += height;
    }

    /// Makes room below a row, which must not be above earlier ones. Returns
    /// how much was already there.
    pub fn add(&mut self, row: usize, height: f64) -> f64 {
        let total = self.total();
        match self.list.last_mut() {
            Some(last) if last.0 == row => {
                last.1 += height;
                total - self.before(row)
            }
            _ => {
                self.list.push((row, total + height));
                0.0
            }
        }
    }

    pub fn total(&self) -> f64 {
        self.list.last().map_or(self.top, |g| g.1)
    }

    /// Height of all gaps above a row.
    pub fn before(&self, row: usize) -> f64 {
        let i = self.list.partition_point(|g| g.0 < row);
        i.checked_sub(1).map_or(self.top, |i| self.list[i].1)
    }

    /// The row at a height, and which part of it. Gaps belong to the row
    /// above them.
    pub fn row_at(&self, y: f64, h: f64) -> f64 {
        let i = self.list.partition_point(|g| (g.0 + 1) as f64 * h + g.1 <= y);
        let row = ((y - i.checked_sub(1).map_or(self.top, |i| self.list[i].1)) / h).max(0.0);
        match self.list.get(i) {
            Some(g) if row >= (g.0 + 1) as f64 => (g.0 + 1) as f64 - 1e-6,
            _ => row,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_shift_rows() {
        let mut g = Gaps::default();
        assert_eq!((g.row_at(25.0, 10.0), g.before(9)), (2.5, 0.0));
        assert_eq!(g.add(1, 5.0), 0.0);
        assert_eq!(g.add(1, 7.0), 5.0);
        assert_eq!(g.add(4, 20.0), 0.0);
        assert_eq!([0, 1, 2, 4, 5, 9].map(|r| g.before(r)), [0.0, 0.0, 12.0, 12.0, 32.0, 32.0]);
        let row = |y: f64| g.row_at(y, 10.0) as usize;
        assert_eq!(
            [0.0, 19.0, 20.0, 31.9, 32.0, 61.9, 62.0, 81.9, 82.0].map(row),
            [0, 1, 1, 1, 2, 4, 4, 4, 5]
        );
        // Every row begins where it is found again.
        for r in 0..12 {
            assert_eq!(row(r as f64 * 10.0 + g.before(r)), r);
        }
        let mut g = Gaps::default();
        g.add_top(30.0);
        g.add(0, 5.0);
        assert_eq!((g.before(0), g.before(1), g.total()), (30.0, 35.0, 35.0));
        assert_eq!([0.0, 30.0, 44.0, 45.0].map(|y| g.row_at(y, 10.0) as usize), [0, 0, 0, 1]);
    }
}
