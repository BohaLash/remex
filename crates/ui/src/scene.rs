//! What gets drawn: a flat list of shapes that any graphics API can show with
//! a single draw call.

use remex_theme::{Color, Image};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Smaller by left, top, right and bottom margins.
    pub fn inset(&self, [l, t, r, b]: [f32; 4]) -> Rect {
        Rect::new(self.x + l, self.y + t, (self.w - l - r).max(0.0), (self.h - t - b).max(0.0))
    }

    pub fn grow(&self, by: f32) -> Rect {
        Rect::new(self.x - by, self.y - by, self.w + by * 2.0, self.h + by * 2.0)
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(
            x,
            y,
            (self.right().min(o.right()) - x).max(0.0),
            (self.bottom().min(o.bottom()) - y).max(0.0),
        )
    }

    /// A rectangle of the given size in the middle of this one.
    pub fn center(&self, w: f32, h: f32) -> Rect {
        Rect::new(self.x + (self.w - w) / 2.0, self.y + (self.h - h) / 2.0, w, h)
    }

    pub fn cut_left(&mut self, w: f32) -> Rect {
        let w = w.min(self.w);
        let out = Rect { w, ..*self };
        (self.x, self.w) = (self.x + w, self.w - w);
        out
    }

    pub fn cut_right(&mut self, w: f32) -> Rect {
        let w = w.min(self.w);
        self.w -= w;
        Rect { x: self.right(), w, ..*self }
    }

    pub fn cut_top(&mut self, h: f32) -> Rect {
        let h = h.min(self.h);
        let out = Rect { h, ..*self };
        (self.y, self.h) = (self.y + h, self.h - h);
        out
    }

    pub fn cut_bottom(&mut self, h: f32) -> Rect {
        let h = h.min(self.h);
        self.h -= h;
        Rect { y: self.bottom(), h, ..*self }
    }
}

/// Values of `Instance::shape[2]`.
pub mod kind {
    pub const RECT: f32 = 0.0;
    pub const GLYPH: f32 = 1.0;
    pub const IMAGE: f32 = 2.0;
    pub const SHADOW: f32 = 3.0;
    pub const SQUIGGLE: f32 = 4.0;
    pub const SEGMENT: f32 = 5.0;
    pub const DOTS: f32 = 6.0;
}

/// One shape, in physical pixels. The layout is shared with the shaders.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    /// Left, top, width, height.
    pub rect: [f32; 4],
    /// Left, top, right, bottom of what may be drawn.
    pub clip: [f32; 4],
    /// Place in the atlas; for segments their two ends.
    pub uv: [f32; 4],
    pub color: [f32; 4],
    /// Corner radius, border width or thickness, kind, and which corners are
    /// round as bits, where 0 stands for all.
    pub shape: [f32; 4],
}

/// A bitmap in the atlas of the backend. Sizes are in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sprite {
    pub uv: [f32; 4],
    /// From the pen position on the baseline to the top left corner.
    pub offset: [f32; 2],
    pub size: [f32; 2],
    /// Has colors of its own instead of only coverage.
    pub colored: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontSpec {
    /// Empty for the font of the system, `monospace` for its monospaced one.
    pub family: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontId(pub u32);

/// Measures in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
}

/// Fonts and bitmaps, provided by the platform.
pub trait Backend {
    fn font(&self, spec: &FontSpec) -> FontId;
    fn metrics(&self, font: FontId) -> FontMetrics;
    fn advance(&self, font: FontId, cluster: &str) -> f32;
    /// Bitmap of a cluster, moved right by `shift` quarters of a pixel.
    fn glyph(&self, font: FontId, cluster: &str, scale: f32, shift: u8) -> Option<Sprite>;
    fn image(&self, key: &str, load: &mut dyn FnMut() -> Option<Image>) -> Option<Sprite>;
    /// Reads the file of a picture.
    fn decode(&self, file: &[u8]) -> Option<Image> {
        remex_theme::decode_png(file)
    }
    /// Changes when the atlas was emptied, which makes older sprites invalid.
    fn generation(&self) -> u64;
}

#[derive(Default)]
pub struct Scene {
    pub background: Color,
    pub instances: Vec<Instance>,
}

pub fn rgba(c: Color) -> [f32; 4] {
    [c.r, c.g, c.b, c.a]
}
