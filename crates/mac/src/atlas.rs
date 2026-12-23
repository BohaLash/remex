//! Packs bitmaps into textures. Works without a graphics device, so that text
//! can be prepared while Metal is still starting.

use std::cell::RefCell;

/// Width of a page, and how high it can become.
pub const SIZE: usize = 2048;

/// Pages begin this high and double when they are full, since most windows
/// need little.
const FIRST: usize = 256;

/// Pixels to copy into the texture before the next frame.
pub struct Upload {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u8>,
}

struct Shelf {
    y: usize,
    h: usize,
    x: usize,
}

#[derive(Default)]
struct Page {
    shelves: Vec<Shelf>,
    bottom: usize,
    uploads: Vec<Upload>,
}

impl Page {
    /// Finds a place, with a pixel between bitmaps.
    fn place(&mut self, w: usize, h: usize) -> Option<(usize, usize)> {
        let (w, h) = (w + 1, h + 1);
        let fits = |s: &&mut Shelf| s.h >= h && s.h <= h + h / 3 + 2 && s.x + w <= SIZE;
        if let Some(s) = self.shelves.iter_mut().filter(fits).min_by_key(|s| s.h) {
            let at = (s.x, s.y);
            s.x += w;
            return Some(at);
        }
        if self.bottom + h > SIZE || w > SIZE {
            return None;
        }
        let y = self.bottom;
        self.bottom += h;
        self.shelves.push(Shelf { y, h, x: w });
        Some((0, y))
    }
}

/// One page for coverage (one byte a pixel) and one for colors (four bytes).
#[derive(Default)]
pub struct Atlas {
    pages: RefCell<[Page; 2]>,
}

impl Atlas {
    /// Adds a bitmap and returns its place as left, top, right and bottom in
    /// pixels, or nothing if the page is full.
    pub fn add(&self, colored: bool, w: usize, h: usize, pixels: Vec<u8>) -> Option<[f32; 4]> {
        debug_assert_eq!(pixels.len(), w * h * if colored { 4 } else { 1 });
        let page = &mut self.pages.borrow_mut()[usize::from(colored)];
        let (x, y) = page.place(w, h)?;
        page.uploads.push(Upload { x, y, w, h, pixels });
        Some([x, y, x + w, y + h].map(|v| v as f32))
    }

    pub fn clear(&self) {
        *self.pages.borrow_mut() = Default::default();
    }

    /// How high the textures have to be. Without colors, which are rarely
    /// needed, their page is empty.
    pub fn heights(&self) -> [usize; 2] {
        self.pages.borrow().each_ref().map(|p| match p.bottom {
            0 => 0,
            b => b.next_power_of_two().max(FIRST),
        })
    }

    pub fn take_uploads(&self) -> [Vec<Upload>; 2] {
        let mut pages = self.pages.borrow_mut();
        let [a, b] = &mut *pages;
        [std::mem::take(&mut a.uploads), std::mem::take(&mut b.uploads)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_without_overlap() {
        let a = Atlas::default();
        let mut places: Vec<[usize; 4]> = vec![];
        let mut full = false;
        assert_eq!(a.heights(), [0, 0]);
        for i in 0..40_000 {
            let (w, h) = (10 + i * 7 % 23, 14 + i * 5 % 19);
            match a.add(false, w, h, vec![0; w * h]) {
                Some(uv) => places.push(uv.map(|v| v as usize)),
                None => {
                    full = true;
                    break;
                }
            }
        }
        assert!(full && places.len() > 4000, "{}", places.len());
        assert_eq!(a.heights(), [SIZE, 0]);
        let mut used = vec![false; SIZE * SIZE];
        for [x, y, right, bottom] in places {
            for y in y..bottom {
                for x in x..right {
                    assert!(!std::mem::replace(&mut used[y * SIZE + x], true));
                }
            }
        }
        a.clear();
        assert!(a.add(false, 10, 10, vec![0; 100]).is_some());
        assert_eq!(a.heights(), [FIRST, 0]);
    }
}
