//! Drawing with the rules of a theme.

use crate::scene::{Backend, FontId, FontSpec, Instance, Rect, Scene, kind, rgba};
use remex_config::Packages;
use remex_theme::{Attrs, Color, Node, Props, Theme, Tween};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

/// Opacities on their way to a new value.
#[derive(Default)]
pub struct Animations {
    values: HashMap<u64, (f32, bool)>,
    pub active: bool,
    pub seconds: f32,
}

impl Animations {
    fn step(&mut self, key: u64, t: Tween) -> f32 {
        if t.speed <= 0.0 {
            return t.target;
        }
        let v = self.values.entry(key).or_insert((t.target, true));
        v.1 = true;
        let left = t.target - v.0;
        if left != 0.0 {
            let step = t.speed * self.seconds;
            v.0 = if left.abs() <= step { t.target } else { v.0 + step.copysign(left) };
            self.active |= v.0 != t.target;
        }
        if t.smooth { v.0 * v.0 * (3.0 - 2.0 * v.0) } else { v.0 }
    }

    /// Brings a position closer to where it should be: fast at first, then
    /// slower. Returns whether it arrived.
    pub fn slide(&mut self, at: &mut f32, to: f32) -> bool {
        *at += (to - *at) * (1.0 - (-22.0 * self.seconds).exp());
        let there = (to - *at).abs() < 0.5;
        if there {
            *at = to;
        }
        self.active |= !there;
        there
    }

    /// Forgets controls that were not drawn in the last frame.
    pub fn next_frame(&mut self, seconds: f32) {
        self.values.retain(|_, v| std::mem::take(&mut v.1));
        self.active = false;
        self.seconds = seconds;
    }
}

pub struct Painter<'a> {
    pub scene: &'a mut Scene,
    pub backend: &'a dyn Backend,
    pub packages: &'a Packages,
    pub theme: Rc<Theme>,
    pub animations: &'a mut Animations,
    pub scale: f32,
    /// Position of the mouse, unless something on top covers it.
    pub mouse: Option<(f32, f32)>,
    /// Background of the color scheme, for `tint_index`.
    pub scheme_background: Color,
    pub path: Vec<Node<'static>>,
    clips: Vec<Rect>,
    /// Tells controls of the same class apart for animations.
    key: u64,
}

impl<'a> Painter<'a> {
    pub fn new(
        scene: &'a mut Scene,
        backend: &'a dyn Backend,
        packages: &'a Packages,
        theme: Rc<Theme>,
        animations: &'a mut Animations,
        scale: f32,
        size: (f32, f32),
    ) -> Painter<'a> {
        Painter {
            scene,
            backend,
            packages,
            theme,
            animations,
            scale,
            mouse: None,
            scheme_background: Color::BLACK,
            path: vec![],
            clips: vec![Rect::new(0.0, 0.0, size.0, size.1)],
            key: 0,
        }
    }

    // Shapes

    pub fn clip(&self) -> Rect {
        *self.clips.last().expect("there is always one")
    }

    pub fn clipped<T>(&mut self, r: Rect, f: impl FnOnce(&mut Self) -> T) -> T {
        self.clips.push(self.clip().intersect(&r));
        let out = f(self);
        self.clips.pop();
        out
    }

    /// Draws over everything, whatever the current clip is.
    pub fn on_top<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.clips.push(self.clips[0]);
        let out = f(self);
        self.clips.pop();
        out
    }

    fn push(&mut self, r: Rect, uv: [f32; 4], color: Color, shape: [f32; 4]) {
        let c = self.clip();
        let slack = 1.0;
        if color.a <= 0.0
            || r.x > c.right() + slack
            || r.y > c.bottom() + slack
            || r.right() < c.x - slack
            || r.bottom() < c.y - slack
        {
            return;
        }
        let s = self.scale;
        self.scene.instances.push(Instance {
            rect: [r.x * s, r.y * s, r.w * s, r.h * s],
            clip: [(c.x * s).round(), (c.y * s).round(), (c.right() * s).round(), (c.bottom() * s).round()],
            uv,
            color: rgba(color),
            shape,
        });
    }

    /// Aligns a rectangle with the physical pixels.
    pub fn snap(&self, r: Rect) -> Rect {
        let s = self.scale;
        let (x, y) = ((r.x * s).round() / s, (r.y * s).round() / s);
        Rect::new(x, y, (r.right() * s).round() / s - x, (r.bottom() * s).round() / s - y)
    }

    pub fn rect(&mut self, r: Rect, color: Color) {
        self.push(self.snap(r), [0.0; 4], color, [0.0, 0.0, kind::RECT, 0.0]);
    }

    pub fn rounded(&mut self, r: Rect, color: Color, radius: f32) {
        self.push(self.snap(r), [0.0; 4], color, [radius * self.scale, 0.0, kind::RECT, 0.0]);
    }

    /// Rounds only some corners: bits for top left, top right, bottom left and
    /// bottom right.
    pub fn corners(&mut self, r: Rect, color: Color, radius: f32, corners: u8) {
        let radius = if corners == 0 { 0.0 } else { radius * self.scale };
        self.push(self.snap(r), [0.0; 4], color, [radius, 0.0, kind::RECT, f32::from(corners % 15)]);
    }

    /// An image at its natural size in the middle of a rectangle.
    pub fn image(&mut self, path: &str, r: Rect, color: Color) {
        self.nine_slice(path, r, [0.0; 4], true, color);
    }

    /// Outline inside of a rectangle.
    pub fn outline(&mut self, r: Rect, color: Color, radius: f32, width: f32) {
        self.push(self.snap(r), [0.0; 4], color, [radius * self.scale, width * self.scale, kind::RECT, 0.0]);
    }

    /// The same with only some corners round, see [`Painter::corners`].
    pub fn outline_corners(&mut self, r: Rect, color: Color, radius: f32, corners: u8, width: f32) {
        let radius = if corners == 0 { 0.0 } else { radius * self.scale };
        let shape = [radius, width * self.scale, kind::RECT, f32::from(corners % 15)];
        self.push(self.snap(r), [0.0; 4], color, shape);
    }

    pub fn shadow(&mut self, r: Rect, color: Color, blur: f32) {
        self.push(r.grow(blur), [0.0; 4], color, [blur * self.scale, 0.0, kind::SHADOW, 0.0]);
    }

    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32, color: Color) {
        let r = Rect::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs()).grow(width + 1.0);
        let s = self.scale;
        let uv = [a.0 * s, a.1 * s, b.0 * s, b.1 * s];
        self.push(r, uv, color, [0.0, width * s, kind::SEGMENT, 0.0]);
    }

    pub fn squiggle(&mut self, x: f32, y: f32, w: f32, color: Color) {
        self.push(Rect::new(x, y - 1.0, w, 4.0), [0.0; 4], color, [0.0, self.scale, kind::SQUIGGLE, 0.0]);
    }

    pub fn dots(&mut self, r: Rect, color: Color) {
        self.push(self.snap(r), [0.0; 4], color, [0.0, self.scale, kind::DOTS, 0.0]);
    }

    // Text

    pub fn glyph(&mut self, font: FontId, cluster: &str, x: f32, baseline: f32, color: Color) {
        let s = self.scale;
        let px = x * s;
        let (whole, part) = (px.floor(), px - px.floor());
        let Some(g) = self.backend.glyph(font, cluster, s, (part * 4.0) as u8) else { return };
        let (gx, gy) = (whole + g.offset[0], (baseline * s).round() + g.offset[1]);
        let r = Rect::new(gx / s, gy / s, g.size[0] / s, g.size[1] / s);
        let (kind, color) = match g.colored {
            true => (kind::IMAGE, Color::WHITE.fade(color.a)),
            false => (kind::GLYPH, color),
        };
        self.push(r, g.uv, color, [0.0, 0.0, kind, 0.0]);
    }

    pub fn text_width(&self, font: FontId, text: &str) -> f32 {
        clusters(text).map(|c| self.backend.advance(font, c)).sum()
    }

    /// Draws a line of text and returns where it ends.
    pub fn text(&mut self, font: FontId, text: &str, mut x: f32, baseline: f32, color: Color) -> f32 {
        for c in clusters(text) {
            self.glyph(font, c, x, baseline, color);
            x += self.backend.advance(font, c);
        }
        x
    }

    /// Baseline that centers text of a font in a row.
    pub fn baseline(&self, font: FontId, r: Rect) -> f32 {
        let m = self.backend.metrics(font);
        r.y + (r.h + m.ascent - m.descent) / 2.0
    }

    /// Text in a box, cut with an ellipsis if it is too long.
    pub fn label(&mut self, font: FontId, text: &str, r: Rect, color: Color) -> f32 {
        let y = self.baseline(font, r);
        if self.text_width(font, text) <= r.w + 0.5 {
            return self.text(font, text, r.x, y, color);
        }
        let dots = self.backend.advance(font, "…");
        let mut x = r.x;
        for c in clusters(text) {
            let w = self.backend.advance(font, c);
            if x + w + dots > r.right() {
                break;
            }
            self.glyph(font, c, x, y, color);
            x += w;
        }
        if x + dots <= r.right() {
            self.glyph(font, "…", x, y, color);
        }
        x + dots
    }

    /// Text whose letters at some positions have another color.
    pub fn marked_label(
        &mut self,
        font: FontId,
        text: &str,
        at: &[usize],
        r: Rect,
        colors: [Color; 2],
    ) -> f32 {
        let y = self.baseline(font, r);
        let (mut x, mut i) = (r.x, 0);
        for c in clusters(text) {
            let w = self.backend.advance(font, c);
            if x + w > r.right() {
                break;
            }
            let hit = at.binary_search(&i).is_ok();
            self.glyph(font, c, x, y, colors[usize::from(hit)]);
            x += w;
            i += c.len();
        }
        x
    }

    // Controls

    pub fn hovered(&self, r: Rect) -> bool {
        self.mouse.is_some_and(|m| self.clip().intersect(&r).contains(m))
    }

    /// Properties of a control inside of the current one.
    pub fn props(&mut self, class: &'static str, attrs: Attrs) -> Rc<Props> {
        self.path.push(Node { class, attrs });
        let p = self.theme.props(&self.path);
        self.path.pop();
        p
    }

    /// Draws a control and what is in it.
    pub fn node<T>(
        &mut self,
        class: &'static str,
        attrs: Attrs,
        key: u64,
        r: Rect,
        f: impl FnOnce(&mut Self, &Props) -> T,
    ) -> T {
        self.path.push(Node { class, attrs });
        let before = self.key;
        let mut h = DefaultHasher::new();
        (before, class, key).hash(&mut h);
        self.key = h.finish();
        let p = self.theme.props(&self.path);
        self.layers(&p, r);
        let out = f(self, &p);
        self.key = before;
        self.path.pop();
        out
    }

    /// Draws a control that contains nothing else.
    pub fn leaf(&mut self, class: &'static str, attrs: Attrs, key: u64, r: Rect) {
        self.node(class, attrs, key, r, |_, _| {});
    }

    pub fn layers(&mut self, p: &Props, r: Rect) {
        let radius = p.num("corner_radius").unwrap_or(0.0);
        let tinted = p.num("tint_index").map(|n| n as usize);
        for (i, l) in p.layers.iter().enumerate() {
            let opacity = self.animations.step(self.key.wrapping_add(i as u64 + 1), l.opacity);
            if opacity <= 0.0 {
                continue;
            }
            let mut tint = l.tint;
            if tinted == Some(i) {
                let mut c = self.scheme_background;
                if let Some(m) = p.color("tint_modifier") {
                    c = m.over(c);
                }
                tint = Some(c);
            }
            match &l.texture {
                Some(t) => {
                    let t = t.clone();
                    let color = tint.unwrap_or(Color::WHITE).fade(opacity);
                    self.nine_slice(&t, r, l.inner_margin, l.draw_center, color);
                }
                None => {
                    if let Some(c) = tint {
                        self.rounded(r, c.fade(opacity), radius);
                    }
                }
            }
        }
    }

    /// The image of a theme and how many of its pixels make a point.
    fn texture(&self, path: &str) -> Option<(crate::scene::Sprite, f32)> {
        let full = if path.starts_with("Packages/") { path.to_owned() } else { format!("Packages/{path}") };
        let (stem, ext) = full.rsplit_once('.')?;
        let big = format!("{stem}@2x.{ext}");
        let load = |path: &str| {
            let mut load = || self.backend.decode(&self.packages.read(path)?);
            self.backend.image(path, &mut load)
        };
        if self.scale > 1.0
            && let Some(s) = load(&big)
        {
            return Some((s, 2.0));
        }
        load(&full).map(|s| (s, 1.0)).or_else(|| load(&big).map(|s| (s, 2.0)))
    }

    /// Natural size of an image in points.
    pub fn texture_size(&self, path: &str) -> Option<(f32, f32)> {
        self.texture(path).map(|(s, d)| (s.size[0] / d, s.size[1] / d))
    }

    /// A picture that fills a rectangle.
    pub fn sprite(&mut self, sprite: Option<crate::scene::Sprite>, r: Rect) {
        if let Some(s) = sprite {
            self.push(self.snap(r), s.uv, Color::WHITE, [0.0, 0.0, kind::IMAGE, 0.0]);
        }
    }

    /// The size of a picture with a name that is only its own.
    pub fn picture_size(
        &self,
        key: &str,
        load: &mut dyn FnMut() -> Option<remex_theme::Image>,
    ) -> Option<(f32, f32)> {
        self.backend.image(key, load).map(|s| (s.size[0], s.size[1]))
    }

    /// An image that fills a rectangle.
    pub fn stretched(&mut self, path: &str, r: Rect) {
        if let Some((s, _)) = self.texture(path) {
            self.push(self.snap(r), s.uv, Color::WHITE, [0.0, 0.0, kind::IMAGE, 0.0]);
        }
    }

    /// Stretches the middle of an image and keeps its margins.
    fn nine_slice(&mut self, path: &str, r: Rect, m: [f32; 4], center: bool, color: Color) {
        let Some((s, density)) = self.texture(path) else { return };
        let (w, h) = (s.size[0] / density, s.size[1] / density);
        let shape = [0.0, 0.0, kind::IMAGE, 0.0];
        if m == [0.0; 4] {
            // Plain images keep their size and sit in the middle.
            let r = if r.w >= w && r.h >= h { r.center(w, h) } else { r };
            return self.push(self.snap(r), s.uv, color, shape);
        }
        let [l, t, right, b] = m;
        let xs = [r.x, r.x + l.min(r.w), (r.right() - right).max(r.x), r.right()];
        let ys = [r.y, r.y + t.min(r.h), (r.bottom() - b).max(r.y), r.bottom()];
        let us = [0.0, l / w, 1.0 - right / w, 1.0].map(|u| s.uv[0] + (s.uv[2] - s.uv[0]) * u);
        let vs = [0.0, t / h, 1.0 - b / h, 1.0].map(|v| s.uv[1] + (s.uv[3] - s.uv[1]) * v);
        for y in 0..3 {
            for x in 0..3 {
                let part = Rect::new(xs[x], ys[y], xs[x + 1] - xs[x], ys[y + 1] - ys[y]);
                if part.w > 0.0 && part.h > 0.0 && (center || x != 1 || y != 1) {
                    self.push(self.snap(part), [us[x], vs[y], us[x + 1], vs[y + 1]], color, shape);
                }
            }
        }
    }

    /// Font described by `font.*` properties.
    pub fn font(&self, p: &Props, default_size: f32) -> FontId {
        self.backend.font(&FontSpec {
            family: p.str("font.face").filter(|f| *f != "system").unwrap_or("").to_owned(),
            size: p.num("font.size").unwrap_or(default_size),
            bold: p.bool("font.bold", false),
            italic: p.bool("font.italic", false),
        })
    }

    /// Text color of a label.
    pub fn text_color(&self, p: &Props) -> Color {
        let c = p.color("fg").or(p.color("color")).unwrap_or(Color::new(0.6, 0.6, 0.6, 1.0));
        c.fade(p.tween("opacity").map_or(1.0, |o| o.target))
    }

    /// An icon of the theme, or a drawing of our own if it has none.
    pub fn icon(
        &mut self,
        class: &'static str,
        attrs: Attrs,
        key: u64,
        r: Rect,
        draw: fn(&mut Self, Rect, Color),
    ) {
        self.node(class, attrs, key, r, |p, props| {
            if props.layers.iter().all(|l| l.texture.is_none())
                && let Some(c) = props.color("color").or(props.color("fg"))
            {
                draw(p, r, c);
            }
        });
    }
}

/// Splits text into what a reader sees as characters.
pub fn clusters(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (c, r) = rest.split_at(remex_editor::layout::cluster_len(rest));
        rest = r;
        Some(c)
    })
}

// Icons drawn without images

pub fn cross(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(7.0, 7.0);
    p.line((r.x, r.y), (r.right(), r.bottom()), 1.25, c);
    p.line((r.x, r.bottom()), (r.right(), r.y), 1.25, c);
}

pub fn dot(p: &mut Painter, r: Rect, c: Color) {
    p.rounded(r.center(8.0, 8.0), c, 4.0);
}

pub fn chevron_right(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(4.0, 8.0);
    p.line((r.x, r.y), (r.right(), r.y + 4.0), 1.25, c);
    p.line((r.right(), r.y + 4.0), (r.x, r.bottom()), 1.25, c);
}

pub fn chevron_down(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(8.0, 4.0);
    p.line((r.x, r.y), (r.x + 4.0, r.bottom()), 1.25, c);
    p.line((r.x + 4.0, r.bottom()), (r.right(), r.y), 1.25, c);
}

pub fn chevron_up(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(8.0, 4.0);
    p.line((r.x, r.bottom()), (r.x + 4.0, r.y), 1.25, c);
    p.line((r.x + 4.0, r.y), (r.right(), r.bottom()), 1.25, c);
}

pub fn check(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(9.0, 7.0);
    p.line((r.x, r.y + 3.5), (r.x + 3.0, r.bottom()), 1.5, c);
    p.line((r.x + 3.0, r.bottom()), (r.right(), r.y), 1.5, c);
}

pub fn folder(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(14.0, 11.0);
    p.rounded(Rect::new(r.x, r.y, 6.5, 5.0), c, 1.5);
    p.rounded(Rect::new(r.x, r.y + 2.0, r.w, 9.0), c, 1.5);
}

pub fn file(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(9.0, 12.0);
    p.outline(r, c, 1.5, 1.0);
}

/// A page with a folded corner.
pub fn page(p: &mut Painter, r: Rect, c: Color) {
    let r = p.snap(r.center(10.0, 13.0)).inset([0.5; 4]);
    let (left, right, top, bottom, fold) = (r.x, r.right(), r.y, r.bottom(), 4.0);
    let line = [
        (right - fold, top + fold),
        (right - fold, top),
        (left, top),
        (left, bottom),
        (right, bottom),
        (right, top + fold),
        (right - fold, top + fold),
        (right - fold, top),
        (right, top + fold),
    ];
    for l in line.windows(2) {
        p.line(l[0], l[1], 1.0, c);
    }
}

pub fn plus(p: &mut Painter, r: Rect, c: Color) {
    let r = r.center(9.0, 9.0);
    p.line((r.x, r.y + 4.5), (r.right(), r.y + 4.5), 1.25, c);
    p.line((r.x + 4.5, r.y), (r.x + 4.5, r.bottom()), 1.25, c);
}

pub fn nothing(_: &mut Painter, _: Rect, _: Color) {}
