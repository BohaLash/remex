//! Draws scenes without a graphics card. Only the parts of a window that differ
//! from what is there are drawn, which is less work than a driver would need to
//! get the frame, and no driver has to be loaded.

use remex_ui::atlas::{self, Atlas};
use remex_ui::scene::kind;
use remex_ui::{Instance, Scene};

/// Size of the parts that are compared, in pixels.
const TILE: [usize; 2] = [64, 32];

/// Several threads draw when so many pixels changed.
const MANY: usize = 400_000;

/// Room around a window for its shadow, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// Left, top, right and bottom.
    pub margin: [usize; 4],
    /// Of the corners. 0 if the window fills the screen.
    pub radius: usize,
    /// Darker for the window that gets the keys.
    pub focused: bool,
    pub scale: f32,
}

impl Frame {
    pub fn size(&self, (w, h): (usize, usize)) -> (usize, usize) {
        let [l, t, r, b] = self.margin;
        (w + l + r, h + t + b)
    }
}

/// Pixels as blue, green, red and alpha, which is multiplied into the others.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    /// Pixels from one row to the next.
    pub stride: usize,
}

/// What some memory shows. Belongs to one buffer.
#[derive(Clone, Default, PartialEq)]
pub struct Shown {
    tiles: Vec<u64>,
    size: (usize, usize),
    frame: Frame,
}

/// Left, top, width and height in pixels.
pub type Area = [usize; 4];

#[derive(Default)]
pub struct Raster {
    /// Coverage of glyphs.
    mask: Vec<u8>,
    colors: Vec<u32>,
    generation: u64,
    /// How the next picture looks.
    next: Shown,
    /// Which shapes are in each row of tiles.
    rows: Vec<Vec<u32>>,
    curves: Option<Box<Curves>>,
}

/// Coverage as it has to be for each brightness of the text. Blending does not
/// happen in linear light, which would make bright text on dark ground too thin.
type Curves = [[u8; 256]; 8];

fn curves() -> Box<Curves> {
    let mut out = Box::new([[0; 256]; 8]);
    for (i, curve) in out.iter_mut().enumerate() {
        let power = 1.0 - 0.28 * i as f32 / 7.0;
        for (c, to) in curve.iter_mut().enumerate() {
            *to = ((c as f32 / 255.0).powf(power) * 255.0).round() as u8;
        }
    }
    out
}

fn mix(hash: u64, v: u64) -> u64 {
    (hash.rotate_left(5) ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn hash_of(i: &Instance) -> u64 {
    let all = [i.rect, i.clip, i.uv, i.color, i.shape];
    let pair = |p: &[f32]| u64::from(p[0].to_bits()) << 32 | u64::from(p[1].to_bits());
    all.iter().flat_map(|v| [pair(&v[..2]), pair(&v[2..])]).fold(0x51_7C_C1, mix)
}

/// The pixels whose centers are in a range.
fn cover(from: f32, to: f32, end: usize) -> (usize, usize) {
    let at = |v: f32| (v - 0.5).ceil().max(0.0) as usize;
    let to = at(to).min(end);
    (at(from).min(to), to)
}

/// What of a shape can be seen, as left, top, right and bottom.
fn extent(i: &Instance, (w, h): (usize, usize)) -> Option<[usize; 4]> {
    let [x, y, iw, ih] = i.rect;
    let (left, right) = cover(x.max(i.clip[0]), (x + iw).min(i.clip[2]), w);
    let (top, bottom) = cover(y.max(i.clip[1]), (y + ih).min(i.clip[3]), h);
    (left < right && top < bottom).then_some([left, top, right, bottom])
}

impl Raster {
    /// Copies new glyphs. Everything is new after the atlas was emptied.
    pub fn upload(&mut self, atlas: &Atlas, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            (self.mask, self.colors) = Default::default();
        }
        let heights = atlas.heights();
        let [masks, colors] = atlas.take_uploads();
        if self.mask.len() < heights[0] * atlas::SIZE {
            self.mask.resize(heights[0] * atlas::SIZE, 0);
        }
        if self.colors.len() < heights[1] * atlas::SIZE {
            self.colors.resize(heights[1] * atlas::SIZE, 0);
        }
        for u in masks {
            for (y, row) in u.pixels.chunks_exact(u.w).enumerate() {
                self.mask[(u.y + y) * atlas::SIZE + u.x..][..u.w].copy_from_slice(row);
            }
        }
        for u in colors {
            for (y, row) in u.pixels.chunks_exact(u.w * 4).enumerate() {
                let to = &mut self.colors[(u.y + y) * atlas::SIZE + u.x..][..u.w];
                for (to, p) in to.iter_mut().zip(row.as_chunks::<4>().0) {
                    *to = u32::from_le_bytes(*p);
                }
            }
        }
    }

    /// Prepares a picture and returns what of it differs from another one.
    pub fn plan(&mut self, scene: &Scene, size: (usize, usize), frame: Frame, shown: &Shown) -> Vec<Area> {
        let (cols, rows) = (size.0.div_ceil(TILE[0]), size.1.div_ceil(TILE[1]));
        let seed = [scene.background.r, scene.background.g, scene.background.b, scene.background.a];
        let seed = seed.iter().fold(self.generation, |h, c| mix(h, c.to_bits().into()));
        let next = &mut self.next;
        (next.size, next.frame) = (size, frame);
        next.tiles.clear();
        next.tiles.resize(cols * rows, seed);
        self.rows.iter_mut().for_each(Vec::clear);
        self.rows.resize_with(rows, Vec::new);
        for (n, i) in scene.instances.iter().enumerate() {
            let Some([left, top, right, bottom]) = extent(i, size) else { continue };
            let hash = hash_of(i);
            for row in top / TILE[1]..=(bottom - 1) / TILE[1] {
                self.rows[row].push(n as u32);
                for t in &mut next.tiles[row * cols..][left / TILE[0]..=(right - 1) / TILE[0]] {
                    *t = mix(*t, hash);
                }
            }
        }
        if frame.radius > 0 && cols > 0 && rows > 0 {
            // The corners show what is behind them.
            let hash = mix(frame.radius as u64, frame.focused.into());
            for i in [0, cols - 1, (rows - 1) * cols, rows * cols - 1] {
                next.tiles[i] = mix(next.tiles[i], hash);
            }
        }
        self.changes(shown)
    }

    /// Where the planned picture differs from another one.
    fn changes(&self, shown: &Shown) -> Vec<Area> {
        let next = &self.next;
        let (w, h) = next.size;
        if shown.size != next.size || shown.frame != next.frame || shown.tiles.is_empty() {
            let (w, h) = next.frame.size(next.size);
            return vec![[0, 0, w, h]];
        }
        let cols = w.div_ceil(TILE[0]);
        let mut out: Vec<Area> = vec![];
        for row in 0..h.div_ceil(TILE[1]) {
            let (y, bottom) = (row * TILE[1], ((row + 1) * TILE[1]).min(h));
            for (from, to) in runs(&next.tiles, &shown.tiles, row, cols) {
                let (x, right) = (from * TILE[0], (to * TILE[0]).min(w));
                let [x, y] = [x + next.frame.margin[0], y + next.frame.margin[1]];
                let same = |a: &&mut Area| a[0] == x && a[2] == right - from * TILE[0] && a[1] + a[3] == y;
                match out.iter_mut().rev().take(8).find(same) {
                    Some(a) => a[3] += bottom - row * TILE[1],
                    None => out.push([x, y, right - from * TILE[0], bottom - row * TILE[1]]),
                }
            }
        }
        out
    }

    /// Draws the planned picture where it differs from what the canvas shows.
    pub fn draw(&mut self, scene: &Scene, canvas: Canvas, shown: &mut Shown) {
        self.curves.get_or_insert_with(curves);
        let (w, h) = self.next.size;
        let frame = self.next.frame;
        let (cols, stride) = (w.div_ceil(TILE[0]), canvas.stride);
        let fresh = shown.size != self.next.size || shown.frame != frame || shown.tiles.is_empty();
        if fresh {
            shown.tiles.clear();
            draw_shadow(&mut *canvas.pixels, stride, (w, h), &frame);
        }
        let mut bands = vec![];
        let mut count = 0;
        let inside = canvas.pixels[frame.margin[1] * stride..].chunks_mut(stride * TILE[1]);
        for (row, pixels) in inside.enumerate().take(h.div_ceil(TILE[1])) {
            let runs = match fresh {
                true => vec![(0, cols)],
                false => runs(&self.next.tiles, &shown.tiles, row, cols),
            };
            if !runs.is_empty() {
                count += runs.iter().map(|r| (r.1 - r.0) * TILE[0] * TILE[1]).sum::<usize>();
                bands.push((row, runs, pixels));
            }
        }
        let this = &*self;
        let draw = move |(row, runs, pixels): (usize, Vec<(usize, usize)>, &mut [u32])| {
            for (from, to) in runs {
                let top = row * TILE[1];
                let area = [from * TILE[0], top, (to * TILE[0]).min(w), (top + TILE[1]).min(h)];
                let mut b = Band { pixels, stride, left: frame.margin[0], top, area };
                this.draw_area(scene, row, &mut b);
                if frame.radius > 0 {
                    round_corners(&mut b, (w, h), &frame);
                }
            }
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
        if count < MANY || threads < 2 {
            bands.into_iter().for_each(draw);
        } else {
            let mut parts: Vec<Vec<_>> = (0..threads).map(|_| vec![]).collect();
            for (n, b) in bands.into_iter().enumerate() {
                parts[n % threads].push(b);
            }
            std::thread::scope(|s| {
                let own = parts.pop();
                for p in parts {
                    s.spawn(move || p.into_iter().for_each(draw));
                }
                own.into_iter().flatten().for_each(draw);
            });
        }
        shown.clone_from(&self.next);
    }

    /// Remembers what the screen shows now.
    pub fn planned(&self, shown: &mut Shown) {
        shown.clone_from(&self.next);
    }

    fn draw_area(&self, scene: &Scene, row: usize, b: &mut Band) {
        let list = &self.rows[row];
        let [x, y, right, bottom] = b.area;
        // Nothing below a shape that covers everything can be seen.
        let covers = |n: &&u32| {
            let i = &scene.instances[**n as usize];
            i.shape[2] == kind::RECT
                && i.shape[0] <= 0.0
                && i.shape[1] <= 0.0
                && i.color[3] >= 1.0
                && extent(i, self.next.size)
                    .is_some_and(|e| e[0] <= x && e[1] <= y && e[2] >= right && e[3] >= bottom)
        };
        let first = list.iter().rev().position(|n| covers(&n));
        match first {
            None => {
                let c = scene.background;
                let c = pack([c.r, c.g, c.b, 1.0]);
                (y..bottom).for_each(|y| b.row(y, x, right).fill(c));
            }
            Some(_) => {}
        }
        for n in &list[first.map_or(0, |f| list.len() - 1 - f)..] {
            let i = &scene.instances[*n as usize];
            let Some(e) = extent(i, self.next.size) else { continue };
            let e = [e[0].max(x), e[1].max(y), e[2].min(right), e[3].min(bottom)];
            if e[0] >= e[2] || e[1] >= e[3] {
                continue;
            }
            match i.shape[2] {
                kind::GLYPH => self.glyph(b, i, e),
                kind::IMAGE => self.image(b, i, e),
                kind::RECT if i.shape[0] <= 0.0 && i.shape[1] <= 0.0 => {
                    let c = Ink::new(i.color);
                    (e[1]..e[3]).for_each(|y| c.fill(b.row(y, e[0], e[2]), 255));
                }
                kind::RECT => rounded(b, i, e),
                kind::SHADOW => shadow(b, i, e),
                _ => stroke(b, i, e),
            }
        }
    }

    fn glyph(&self, b: &mut Band, i: &Instance, [left, top, right, bottom]: [usize; 4]) {
        let from = |at: usize, rect: f32, uv: f32| (at as f32 + 0.5 - rect + uv) as usize;
        let (u, v) = (from(left, i.rect[0], i.uv[0]), from(top, i.rect[1], i.uv[1]));
        let ink = Ink::new(i.color);
        let light = i.color[0] * 0.3 + i.color[1] * 0.59 + i.color[2] * 0.11;
        let Some(curves) = &self.curves else { return };
        let curve = &curves[((light * 7.0).round() as usize).min(7)];
        for y in top..bottom {
            let start = (v + y - top) * atlas::SIZE + u;
            let Some(mask) = self.mask.get(start..start + right - left) else { return };
            for (to, m) in b.row(y, left, right).iter_mut().zip(mask) {
                if *m != 0 {
                    ink.dot(to, curve[usize::from(*m)].into());
                }
            }
        }
    }

    /// Pictures and colorful letters, whose colors have the alpha in them.
    fn image(&self, b: &mut Band, i: &Instance, [left, top, right, bottom]: [usize; 4]) {
        let [u0, v0, u1, v1] = i.uv;
        let ratio = [(u1 - u0) / i.rect[2].max(0.01), (v1 - v0) / i.rect[3].max(0.01)];
        let tint = [i.color[2], i.color[1], i.color[0], 1.0].map(|c| c * i.color[3]);
        let plain = tint == [1.0; 4];
        let straight =
            |k: usize| (ratio[k] - 1.0).abs() < 0.001 && (i.rect[k] - i.rect[k].round()).abs() < 0.01;
        if straight(0) && straight(1) {
            let from = |at: usize, k: usize| (at as f32 + 0.5 - i.rect[k] + i.uv[k]) as usize;
            let (u, v) = (from(left, 0), from(top, 1));
            for y in top..bottom {
                let start = (v + y - top) * atlas::SIZE + u;
                let Some(colors) = self.colors.get(start..start + right - left) else { return };
                for (to, c) in b.row(y, left, right).iter_mut().zip(colors) {
                    if *c >> 24 != 0 {
                        over(to, if plain { *c } else { tinted(*c, tint) });
                    }
                }
            }
            return;
        }
        // Pictures that become smaller need several samples for each pixel.
        let steps = ratio.map(|r| (r.ceil() as usize).clamp(1, 8));
        let share = 1.0 / (steps[0] * steps[1]) as f32;
        for y in top..bottom {
            for x in left..right {
                let mut sum = [0.0f32; 4];
                for sy in 0..steps[1] {
                    for sx in 0..steps[0] {
                        let at = |p: usize, s: usize, k: usize| {
                            let inside = p as f32 + (s as f32 + 0.5) / steps[k] as f32 - i.rect[k];
                            (i.uv[k] + inside * ratio[k])
                                .clamp(i.uv[k] + 0.5, (i.uv[k + 2] - 0.5).max(i.uv[k] + 0.5))
                        };
                        let c = self.sample(at(x, sx, 0) - 0.5, at(y, sy, 1) - 0.5);
                        (0..4).for_each(|k| sum[k] += c[k] * share);
                    }
                }
                let c = std::array::from_fn(|k| (sum[k] * tint[k] + 0.5) as u8);
                over(&mut b.row(y, x, x + 1)[0], u32::from_le_bytes(c));
            }
        }
    }

    /// The color between four pixels.
    fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |dx: usize, dy: usize| {
            let c = self.colors.get((y0 + dy) * atlas::SIZE + (x0 + dx).min(atlas::SIZE - 1));
            c.copied().unwrap_or(0).to_le_bytes().map(f32::from)
        };
        // The next pixel may belong to a neighbor, but then has no weight.
        let mix = |a: [f32; 4], b: [f32; 4], t: f32| -> [f32; 4] {
            if t <= 0.0 { a } else { std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t) }
        };
        mix(mix(at(0, 0), at(1, 0), fx), mix(at(0, 1), at(1, 1), fx), fy)
    }
}

/// Neighboring tiles of a row that differ.
fn runs(a: &[u64], b: &[u64], row: usize, cols: usize) -> Vec<(usize, usize)> {
    let (a, b) = (&a[row * cols..][..cols], &b[row * cols..][..cols]);
    let mut out: Vec<(usize, usize)> = vec![];
    if a == b {
        return out;
    }
    for i in (0..cols).filter(|i| a[*i] != b[*i]) {
        match out.last_mut() {
            Some(r) if r.1 == i => r.1 += 1,
            _ => out.push((i, i + 1)),
        }
    }
    out
}

/// The pixels of a row of tiles.
struct Band<'a> {
    pixels: &'a mut [u32],
    stride: usize,
    /// Where the window begins in the pixels.
    left: usize,
    top: usize,
    /// What has to be drawn, as left, top, right and bottom.
    area: [usize; 4],
}

impl Band<'_> {
    fn row(&mut self, y: usize, left: usize, right: usize) -> &mut [u32] {
        &mut self.pixels[(y - self.top) * self.stride + self.left + left..][..right - left]
    }
}

fn pack([r, g, b, a]: [f32; 4]) -> u32 {
    let c = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u32;
    ((a * 255.0 + 0.5) as u32) << 24 | c(r) << 16 | c(g) << 8 | c(b)
}

/// Every second byte, with room for a product.
const PAIR: u32 = 0x00FF_00FF;
const HALF: u32 = 0x0080_0080;

/// Between two colors. `a` is how much there is of the first one, of 256.
#[inline]
fn blend(c: u32, to: u32, a: u32) -> u32 {
    let low = ((c & PAIR) * a + (to & PAIR) * (256 - a) + HALF) >> 8 & PAIR;
    let high = ((c >> 8 & PAIR) * a + (to >> 8 & PAIR) * (256 - a) + HALF) & !PAIR;
    low | high
}

/// Puts a color that is multiplied with its alpha over another one.
#[inline]
fn over(to: &mut u32, c: u32) {
    let left = 255 - (c >> 24);
    let part = |pair: u32| {
        let v = pair * left + HALF;
        (v + (v >> 8 & PAIR)) >> 8 & PAIR
    };
    *to = c.wrapping_add(part(*to & PAIR) | part(*to >> 8 & PAIR) << 8);
}

fn tinted(c: u32, tint: [f32; 4]) -> u32 {
    let c = c.to_le_bytes();
    u32::from_le_bytes(std::array::from_fn(|k| (f32::from(c[k]) * tint[k] + 0.5) as u8))
}

/// A color that is put over others with some coverage.
struct Ink {
    /// Without alpha.
    solid: u32,
    /// Of 256.
    alpha: u32,
}

impl Ink {
    fn new(c: [f32; 4]) -> Ink {
        Ink { solid: pack([c[0], c[1], c[2], 1.0]), alpha: (c[3].clamp(0.0, 1.0) * 256.0 + 0.5) as u32 }
    }

    /// Coverage goes from 0 to 255.
    #[inline]
    fn dot(&self, to: &mut u32, coverage: u32) {
        // 255 becomes 256, so that all of the color is taken.
        let a = (coverage + (coverage >> 7)) * self.alpha >> 8;
        *to = if a >= 256 { self.solid } else { blend(self.solid, *to, a) };
    }

    fn fill(&self, to: &mut [u32], coverage: u32) {
        let a = (coverage + (coverage >> 7)) * self.alpha >> 8;
        match a {
            0 => {}
            256.. => to.fill(self.solid),
            _ => to.iter_mut().for_each(|p| *p = blend(self.solid, *p, a)),
        }
    }
}

fn byte(coverage: f32) -> u32 {
    (coverage.clamp(0.0, 1.0) * 255.0 + 0.5) as u32
}

/// Distance to a rectangle with round corners, negative inside.
fn distance((x, y): (f32, f32), rect: [f32; 4], radius: f32, corners: u32) -> f32 {
    let half = [rect[2] * 0.5, rect[3] * 0.5];
    let q = [x - rect[0] - half[0], y - rect[1] - half[1]];
    let bit = u32::from(q[0] > 0.0) + if q[1] > 0.0 { 2 } else { 0 };
    let round = corners == 0 || corners >> bit & 1 != 0;
    let r = if round { radius.min(half[0].min(half[1])) } else { 0.0 };
    let d = [q[0].abs() - half[0] + r, q[1].abs() - half[1] + r];
    let out = [d[0].max(0.0), d[1].max(0.0)];
    let outside = if out[0] > 0.0 && out[1] > 0.0 { out[0].hypot(out[1]) } else { out[0] + out[1] };
    outside + d[0].max(d[1]).min(0.0) - r
}

fn rounded(b: &mut Band, i: &Instance, [left, top, right, bottom]: [usize; 4]) {
    let ink = Ink::new(i.color);
    let [radius, border, _, corners] = i.shape;
    let coverage = |x: usize, y: usize| {
        let d = distance((x as f32 + 0.5, y as f32 + 0.5), i.rect, radius, corners as u32);
        let a = (0.5 - d).clamp(0.0, 1.0);
        byte(if border > 0.0 { a * (0.5 + d + border).clamp(0.0, 1.0) } else { a })
    };
    // Between the corners all pixels of a row are the same.
    let zone = radius.max(border).min(i.rect[2].min(i.rect[3]) * 0.5 + border) + 1.0;
    let from = ((i.rect[0] + zone).ceil().max(0.0) as usize).clamp(left, right);
    let to = ((i.rect[0] + i.rect[2] - zone).floor().max(0.0) as usize).clamp(from, right);
    for y in top..bottom {
        let row = b.row(y, left, right);
        for x in (left..from).chain(to..right) {
            let c = coverage(x, y);
            if c != 0 {
                ink.dot(&mut row[x - left], c);
            }
        }
        if from < to {
            ink.fill(&mut row[from - left..to - left], coverage(from, y));
        }
    }
}

/// How much of a soft edge is left of a place.
fn edge(x: f32, sigma: f32) -> f32 {
    let t = x / (sigma * std::f32::consts::SQRT_2);
    let a = t.abs();
    let e = 1.0 + (0.278_393 + (0.230_389 + 0.078_108 * a * a) * a) * a;
    let e = e * e;
    0.5 + 0.5 * t.signum() * (1.0 - 1.0 / (e * e))
}

/// The part of a shadow for each column or row.
fn profile(range: std::ops::Range<usize>, from: f32, to: f32, sigma: f32) -> Vec<f32> {
    let at = |p: usize| edge(p as f32 + 0.5 - from, sigma) - edge(p as f32 + 0.5 - to, sigma);
    range.map(|p| at(p).clamp(0.0, 1.0)).collect()
}

fn shadow(b: &mut Band, i: &Instance, [left, top, right, bottom]: [usize; 4]) {
    let blur = i.shape[0].max(1.0);
    let ink = Ink::new(i.color);
    let part =
        |range, k: usize| profile(range, i.rect[k] + blur, i.rect[k] + i.rect[k + 2] - blur, blur * 0.45);
    let (xs, ys) = (part(left..right, 0), part(top..bottom, 1));
    for (y, ey) in (top..bottom).zip(ys) {
        for (to, ex) in b.row(y, left, right).iter_mut().zip(&xs) {
            ink.dot(to, byte(ex * ey));
        }
    }
}

/// Lines of all kinds.
fn stroke(b: &mut Band, i: &Instance, [left, top, right, bottom]: [usize; 4]) {
    let ink = Ink::new(i.color);
    let ([x0, y0, _, h], width) = (i.rect, i.shape[1]);
    let coverage = |x: f32, y: f32| match i.shape[2] {
        kind::SQUIGGLE => {
            let amplitude = (h - width) * 0.5;
            let k = std::f32::consts::TAU / (h * 2.0);
            let t = (x - x0) * k;
            let d = (y - y0 - h * 0.5 - t.sin() * amplitude).abs();
            width * 0.5 + 0.5 - d / (1.0 + (t.cos() * amplitude * k).powi(2)).sqrt()
        }
        kind::SEGMENT => {
            let (ab, ap) = ([i.uv[2] - i.uv[0], i.uv[3] - i.uv[1]], [x - i.uv[0], y - i.uv[1]]);
            let t = (ap[0] * ab[0] + ap[1] * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1]).max(0.0001);
            let t = t.clamp(0.0, 1.0);
            width * 0.5 + 0.5 - (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t)
        }
        kind::DOTS => {
            let step = h.max(1.0) * 2.0;
            if (x - x0) % step < step * 0.5 { 1.0 } else { 0.0 }
        }
        _ => 0.0,
    };
    for y in top..bottom {
        for (x, to) in (left..right).zip(b.row(y, left, right)) {
            let c = byte(coverage(x as f32 + 0.5, y as f32 + 0.5));
            if c != 0 {
                ink.dot(to, c);
            }
        }
    }
}

/// How dark the shadow of a window is, and how far below the window it lies.
fn shadow_style(f: &Frame) -> (f32, f32, f32) {
    let largest = f.margin.iter().max().copied().unwrap_or(0) as f32;
    (largest * 0.30, largest * 0.14, if f.focused { 0.42 } else { 0.22 })
}

/// The thin line around a window.
fn line_alpha(f: &Frame) -> f32 {
    if f.focused { 0.42 } else { 0.3 }
}

/// What is behind the corner of a window: its shadow, and the line around it.
fn behind(x: f32, y: f32, (w, h): (f32, f32), f: &Frame) -> u32 {
    let (sigma, down, dark) = shadow_style(f);
    let part = |p: f32, to: f32| (edge(p, sigma) - edge(p - to, sigma)).clamp(0.0, 1.0);
    let shadow = part(x, w) * part(y - down, h) * dark;
    let line = f.scale.round().max(1.0) + 0.5 - distance((x, y), [0.0, 0.0, w, h], f.radius as f32, 0);
    let line = line.clamp(0.0, 1.0) * line_alpha(f);
    pack([0.0, 0.0, 0.0, shadow + line * (1.0 - shadow)])
}

fn draw_shadow(pixels: &mut [u32], stride: usize, (w, h): (usize, usize), f: &Frame) {
    let [l, t, r, b] = f.margin;
    if f.margin == [0; 4] {
        return;
    }
    let (sigma, down, dark) = shadow_style(f);
    let xs = profile(0..w + l + r, l as f32, (l + w) as f32, sigma);
    let ys = profile(0..h + t + b, t as f32 + down, (t + h) as f32 + down, sigma);
    let near = f.scale.ceil() as usize + 1;
    for (y, ey) in ys.iter().enumerate() {
        let row = &mut pixels[y * stride..][..w + l + r];
        let beside = y + near >= t && y < t + h + near;
        for (x, to) in row.iter_mut().enumerate() {
            let inside = y >= t && y < t + h && x >= l && x < l + w;
            if inside {
                continue;
            }
            *to = if beside && x + near >= l && x < l + w + near {
                behind(x as f32 + 0.5 - l as f32, y as f32 + 0.5 - t as f32, (w as f32, h as f32), f)
            } else {
                byte(xs[x] * ey * dark) << 24
            };
        }
    }
}

fn round_corners(b: &mut Band, (w, h): (usize, usize), f: &Frame) {
    let [left, top, right, bottom] = b.area;
    let r = f.radius.min(w / 2).min(h / 2);
    for y in (top..bottom).filter(|y| *y < r || *y >= h - r) {
        for x in (left..right).filter(|x| *x < r || *x >= w - r) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let size = (w as f32, h as f32);
            let d = distance((px, py), [0.0, 0.0, size.0, size.1], f.radius as f32, 0);
            let inside = (0.5 - d).clamp(0.0, 1.0);
            if inside < 1.0 {
                let to = &mut b.row(y, x, x + 1)[0];
                let a = byte(inside);
                let a = a + (a >> 7);
                *to = blend(*to, behind(px, py, size, f), a);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use remex_theme::Color;

    fn rect(rect: [f32; 4], color: [f32; 4], shape: [f32; 4]) -> Instance {
        Instance { rect, clip: [0.0, 0.0, 1e4, 1e4], uv: [0.0; 4], color, shape }
    }

    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    fn draw(r: &mut Raster, s: &Scene, frame: Frame, pixels: &mut [u32], shown: &mut Shown) -> Vec<Area> {
        let (w, _) = frame.size((200, 100));
        let areas = r.plan(s, (200, 100), frame, shown);
        r.draw(s, Canvas { pixels, stride: w }, shown);
        areas
    }

    #[test]
    fn draws_only_what_changed() {
        let mut r = Raster::default();
        let mut s = Scene { background: Color::WHITE, instances: vec![] };
        s.instances.push(rect([10.0, 40.0, 5.0, 5.0], RED, [0.0; 4]));
        let (mut pixels, mut shown) = (vec![0; 200 * 100], Shown::default());
        assert_eq!(draw(&mut r, &s, Frame::default(), &mut pixels, &mut shown), [[0, 0, 200, 100]]);
        assert_eq!([pixels[0], pixels[40 * 200 + 10], pixels[40 * 200 + 15]], [!0, 0xFFFF_0000, !0]);
        assert!(draw(&mut r, &s, Frame::default(), &mut pixels, &mut shown).is_empty());
        pixels[0] = 7;
        // Half transparent, in the tile next to the first one.
        s.instances.push(rect([70.0, 40.0, 5.0, 60.0], [0.0, 0.0, 0.0, 0.5], [0.0; 4]));
        let areas = draw(&mut r, &s, Frame::default(), &mut pixels, &mut shown);
        assert_eq!(areas, [[64, 32, 64, 68]]);
        assert_eq!([pixels[0], pixels[99 * 200 + 74]], [7, 0xFF80_8080]);
        s.background = Color::BLACK;
        assert_eq!(draw(&mut r, &s, Frame::default(), &mut pixels, &mut shown), [[0, 0, 200, 100]]);
        assert_eq!(pixels[0], 0xFF00_0000);
    }

    #[test]
    fn round_shapes() {
        let mut r = Raster::default();
        let mut s = Scene { background: Color::BLACK, instances: vec![] };
        s.instances.push(rect([10.0, 10.0, 80.0, 40.0], RED, [8.0, 0.0, 0.0, 0.0]));
        s.instances.push(rect([110.0, 10.0, 80.0, 40.0], RED, [8.0, 1.0, 0.0, 0.0]));
        let (mut pixels, mut shown) = (vec![0; 200 * 100], Shown::default());
        draw(&mut r, &s, Frame::default(), &mut pixels, &mut shown);
        let at = |x: usize, y: usize| pixels[y * 200 + x] >> 16 & 255;
        assert_eq!(
            [at(10, 10), at(50, 10), at(50, 30), at(89, 49), at(10, 30), at(89, 30)],
            [0, 255, 255, 0, 255, 255]
        );
        assert_eq!(
            [at(110, 10), at(150, 10), at(150, 11), at(150, 30), at(110, 30), at(189, 30)],
            [0, 255, 0, 0, 255, 255]
        );
        assert!((1..255).contains(&at(12, 12)));
    }

    #[test]
    fn windows_with_a_shadow() {
        let mut r = Raster::default();
        let s = Scene { background: Color::WHITE, instances: vec![] };
        let frame = Frame { margin: [20, 16, 20, 24], radius: 10, focused: true, scale: 1.0 };
        let (w, h) = frame.size((200, 100));
        let (mut pixels, mut shown) = (vec![0; w * h], Shown::default());
        assert_eq!(draw(&mut r, &s, frame, &mut pixels, &mut shown), [[0, 0, w, h]]);
        let at = |x: usize, y: usize| pixels[y * w + x];
        // Almost nothing outside, a line at the edge, and a corner that is cut.
        assert!(at(0, 0) >> 24 < 4 && at(100, 15) >> 24 > 90 && at(100, h - 20) >> 24 > 20);
        assert_eq!(at(100, 50), !0);
        assert!(at(20, 16) >> 24 < 200 && at(30, 16) == !0);
        let focused = Frame { focused: false, ..frame };
        assert_eq!(draw(&mut r, &s, focused, &mut pixels, &mut shown).len(), 1);
    }

    #[test]
    fn pictures() {
        let mut r = Raster::default();
        let atlas = Atlas::default();
        let solid = |c: [u8; 4], n: usize| c.repeat(n);
        let a = atlas.add(true, 4, 4, solid([0, 0, 255, 255], 16)).unwrap();
        atlas.add(true, 4, 4, solid([255, 0, 0, 255], 16)).unwrap();
        r.upload(&atlas, 0);
        let mut s = Scene { background: Color::BLACK, instances: vec![] };
        for (x, size) in [(0.0, 4.0), (20.0, 2.0), (40.0, 16.0)] {
            let i = rect([x, 0.0, size, size], [1.0; 4], [0.0, 0.0, kind::IMAGE, 0.0]);
            s.instances.push(Instance { uv: a, ..i });
        }
        let (mut pixels, mut shown) = (vec![0; 200 * 100], Shown::default());
        draw(&mut r, &s, Frame::default(), &mut pixels, &mut shown);
        let red = |x: usize, w: usize| (x..x + w).all(|x| pixels[x] == 0xFFFF_0000);
        assert!(red(0, 4) && red(20, 2) && red(40, 16), "{:X?}", &pixels[..60]);
        assert_eq!([pixels[4], pixels[22], pixels[56]], [0xFF00_0000; 3]);
    }
}
