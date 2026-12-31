//! Fonts and glyph bitmaps from Core Text.

use objc2_app_kit::NSBitmapImageRep;
use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFRange, CFRetained, CFString, CFType, CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGGlyph, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_core_text::{
    CTFont, CTFontOrientation, CTFontSymbolicTraits, CTFontUIFontType, CTLine, CTLineBoundsOptions,
    kCTFontAttributeName, kCTForegroundColorFromContextAttributeName,
};
use objc2_foundation::NSData;
use remex_config::Settings;
use remex_editor::layout::Measure;
use remex_theme::Image;
use remex_ui::atlas::Atlas;
use remex_ui::{Backend, FontId, FontMetrics, FontSpec, Sprite};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::{NonNull, null, null_mut};
use std::rc::Rc;

struct Font {
    ct: CFRetained<CTFont>,
    metrics: FontMetrics,
    leading: f32,
    ascii: [f32; 128],
    wide: RefCell<HashMap<Box<str>, f32>>,
}

/// Bitmaps of the characters of one font at one scale.
struct Glyphs {
    /// Known sprites of ASCII, for each quarter of a pixel.
    ascii: Vec<Option<Option<Sprite>>>,
    other: HashMap<(Box<str>, u8), Option<Sprite>>,
}

impl Default for Glyphs {
    fn default() -> Glyphs {
        Glyphs { ascii: vec![None; 128 * 4], other: HashMap::new() }
    }
}

#[derive(Default)]
pub struct Fonts {
    pub atlas: Atlas,
    fonts: RefCell<Vec<Rc<Font>>>,
    specs: RefCell<Vec<(FontSpec, FontId)>>,
    glyphs: RefCell<HashMap<(FontId, u32), Glyphs>>,
    images: RefCell<HashMap<String, Option<Sprite>>>,
    generation: Cell<u64>,
}

fn named(family: &str, size: f64) -> Option<CFRetained<CTFont>> {
    let name = CFString::from_str(family);
    let font = unsafe { CTFont::with_name(&name, size, null()) };
    // Core Text gives some other font if there is none of that name.
    let is = |s: CFRetained<CFString>| s.to_string().eq_ignore_ascii_case(family);
    let found = unsafe { is(font.family_name()) || is(font.full_name()) || is(font.post_script_name()) };
    found.then_some(font)
}

fn load(spec: &FontSpec) -> CFRetained<CTFont> {
    let size = f64::from(spec.size);
    let system = || unsafe {
        let kind = if spec.bold { CTFontUIFontType::EmphasizedSystem } else { CTFontUIFontType::System };
        CTFont::new_ui_font_for_language(kind, size, None)
    };
    let menlo = || unsafe { CTFont::with_name(&CFString::from_static_str("Menlo-Regular"), size, null()) };
    let font = match spec.family.as_str() {
        "" | "system" => system().unwrap_or_else(menlo),
        "monospace" => menlo(),
        name => named(name, size).unwrap_or_else(menlo),
    };
    let mut want = CTFontSymbolicTraits::empty();
    want.set(CTFontSymbolicTraits::TraitBold, spec.bold);
    want.set(CTFontSymbolicTraits::TraitItalic, spec.italic);
    if want.is_empty() {
        return font;
    }
    let styled = |t| unsafe { font.copy_with_symbolic_traits(size, null(), t, t) };
    // Some families have a bold or an italic, but not both.
    styled(want).or_else(|| styled(CTFontSymbolicTraits::TraitBold & want)).unwrap_or(font)
}

/// The glyph of a single character, if the font itself has it.
fn simple_glyph(font: &CTFont, cluster: &str) -> Option<CGGlyph> {
    let mut chars = cluster.chars();
    let c = chars.next()?;
    if chars.next().is_some() || c as u32 > 0xFFFF {
        return None;
    }
    let (mut unit, mut glyph) = (c as u16, 0);
    let ok = unsafe { font.glyphs_for_characters(NonNull::from(&mut unit), NonNull::from(&mut glyph), 1) };
    (ok && glyph != 0).then_some(glyph)
}

/// A line of text with everything that Core Text does to it.
fn line(font: &CTFont, text: &str) -> CFRetained<CTLine> {
    unsafe {
        let yes = objc2_core_foundation::CFBoolean::new(true);
        let keys: [&CFString; 2] = [kCTFontAttributeName, kCTForegroundColorFromContextAttributeName];
        let values: [&CFType; 2] = [font.as_ref(), yes.as_ref()];
        let attributes = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        let text =
            CFAttributedString::new(None, Some(&CFString::from_str(text)), Some(attributes.as_opaque()))
                .expect("the text is short");
        CTLine::with_attributed_string(&text)
    }
}

impl Font {
    fn new(ct: CFRetained<CTFont>) -> Font {
        let metrics = unsafe { FontMetrics { ascent: ct.ascent() as f32, descent: ct.descent() as f32 } };
        let leading = unsafe { ct.leading() } as f32;
        let mut f = Font { ct, metrics, leading, ascii: [0.0; 128], wide: RefCell::default() };
        let mut units: [u16; 95] = std::array::from_fn(|i| i as u16 + 32);
        let mut glyphs = [0; 95];
        let mut sizes = [CGSize::new(0.0, 0.0); 95];
        unsafe {
            f.ct.glyphs_for_characters(NonNull::from(&mut units[0]), NonNull::from(&mut glyphs[0]), 95);
            let glyphs = NonNull::from(&mut glyphs[0]);
            f.ct.advances_for_glyphs(CTFontOrientation::Horizontal, glyphs, sizes.as_mut_ptr(), 95);
        }
        for (i, s) in sizes.iter().enumerate() {
            f.ascii[i + 32] = s.width as f32;
        }
        f
    }

    fn advance(&self, cluster: &str) -> f32 {
        if let [b] = cluster.as_bytes()
            && *b < 128
        {
            return self.ascii[usize::from(*b)];
        }
        if let Some(w) = self.wide.borrow().get(cluster) {
            return *w;
        }
        let w = match simple_glyph(&self.ct, cluster) {
            Some(mut g) => unsafe {
                let g = NonNull::from(&mut g);
                self.ct.advances_for_glyphs(CTFontOrientation::Horizontal, g, null_mut(), 1)
            },
            None => unsafe { line(&self.ct, cluster).typographic_bounds(null_mut(), null_mut(), null_mut()) },
        } as f32;
        self.wide.borrow_mut().insert(cluster.into(), w);
        w
    }
}

/// Draws a few letters and throws them away, so that Core Text has its caches
/// ready when the first window needs them.
pub fn warm_up() {
    let f = Fonts::default();
    for (family, bold, italic) in
        [("monospace", false, false), ("", false, false), ("", true, false), ("monospace", false, true)]
    {
        let id = f.font(&FontSpec { family: family.into(), size: 12.0, bold, italic });
        for c in ["a", "M", "1", "/"] {
            f.glyph(id, c, 2.0, 0);
        }
    }
}

impl Fonts {
    fn get(&self, id: FontId) -> Rc<Font> {
        self.fonts.borrow()[id.0 as usize].clone()
    }

    /// Adds a bitmap. A full atlas is emptied, and everything drawn again.
    fn store(&self, colored: bool, w: usize, h: usize, pixels: Vec<u8>) -> Option<[f32; 4]> {
        if let Some(uv) = self.atlas.add(colored, w, h, pixels.clone()) {
            return Some(uv);
        }
        self.atlas.clear();
        self.generation.set(self.generation.get() + 1);
        for g in self.glyphs.borrow_mut().values_mut() {
            *g = Glyphs::default();
        }
        self.images.borrow_mut().clear();
        self.atlas.add(colored, w, h, pixels)
    }

    fn draw(&self, font: &Font, cluster: &str, scale: f32, shift: u8) -> Option<Sprite> {
        let scale = f64::from(scale);
        let ct = &font.ct;
        let simple = simple_glyph(ct, cluster);
        let shaped = if simple.is_none() { Some(line(ct, cluster)) } else { None };
        let colored = unsafe {
            let color = |f: &CTFont| f.symbolic_traits().contains(CTFontSymbolicTraits::TraitColorGlyphs);
            let utf16 = cluster.encode_utf16().count() as isize;
            let fallback = || {
                let range = CFRange { location: 0, length: utf16 };
                color(&ct.for_string(&CFString::from_str(cluster), range))
            };
            if simple.is_some() { color(ct) } else { fallback() }
        };
        let mut bounds = match (simple, &shaped) {
            (Some(mut g), _) => unsafe {
                let g = NonNull::from(&mut g);
                ct.bounding_rects_for_glyphs(CTFontOrientation::Horizontal, g, null_mut(), 1)
            },
            (None, Some(l)) => unsafe { l.bounds_with_options(CTLineBoundsOptions::UseGlyphPathBounds) },
            (None, None) => return None,
        };
        if colored && let Some(l) = &shaped {
            // Pictures have no outline to measure.
            let b = unsafe { l.bounds_with_options(CTLineBoundsOptions::empty()) };
            bounds = union(bounds, b);
        }
        if !(bounds.size.width > 0.0 && bounds.size.height > 0.0) || !bounds.origin.x.is_finite() {
            return None;
        }
        // A margin for smoothing around the outline.
        let shift = f64::from(shift) / 4.0;
        let left = (bounds.origin.x * scale + shift).floor() - 1.0;
        let bottom = (bounds.origin.y * scale).floor() - 1.0;
        let right = ((bounds.origin.x + bounds.size.width) * scale + shift).ceil() + 1.0;
        let top = ((bounds.origin.y + bounds.size.height) * scale).ceil() + 1.0;
        let (w, h) = ((right - left) as usize, (top - bottom) as usize);
        if w > 512 || h > 512 {
            return None;
        }
        let bytes = if colored { 4 } else { 1 };
        let mut pixels = vec![0u8; w * h * bytes];
        unsafe {
            let (space, info) = if colored {
                (
                    CGColorSpace::new_device_rgb()?,
                    CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
                )
            } else {
                (CGColorSpace::new_device_gray()?, CGImageAlphaInfo::None.0)
            };
            let data = pixels.as_mut_ptr().cast();
            let context = CGBitmapContextCreate(data, w, h, 8, w * bytes, Some(&space), info)?;
            let c = Some(&*context);
            CGContext::set_allows_font_smoothing(c, true);
            CGContext::set_should_smooth_fonts(c, !colored);
            CGContext::set_allows_font_subpixel_positioning(c, true);
            CGContext::set_should_subpixel_position_fonts(c, true);
            CGContext::set_allows_font_subpixel_quantization(c, false);
            CGContext::set_should_subpixel_quantize_fonts(c, false);
            CGContext::translate_ctm(c, shift - left, -bottom);
            CGContext::scale_ctm(c, scale as CGFloat, scale as CGFloat);
            CGContext::set_gray_fill_color(c, 1.0, 1.0);
            match (simple, &shaped) {
                (Some(mut g), _) => {
                    let mut at = CGPoint::new(0.0, 0.0);
                    ct.draw_glyphs(NonNull::from(&mut g), NonNull::from(&mut at), 1, &context);
                }
                (None, Some(l)) => {
                    CGContext::set_text_position(c, 0.0, 0.0);
                    l.draw(&context);
                }
                (None, None) => {}
            }
        }
        if !pixels.iter().any(|p| *p != 0) {
            return None;
        }
        let uv = self.store(colored, w, h, pixels)?;
        Some(Sprite { uv, offset: [left as f32, -top as f32], size: [w as f32, h as f32], colored })
    }
}

/// Reads a JPEG, GIF, or whatever else macOS knows. Movies show their first
/// picture.
fn decode(file: &[u8]) -> Option<Image> {
    let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(file))?;
    let image = rep.CGImage()?;
    let (width, height) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    if width == 0 || height == 0 || width.max(height) > 8192 {
        return None;
    }
    let mut rgba = vec![0u8; width * height * 4];
    let info = CGImageAlphaInfo::PremultipliedLast.0;
    // Safety: the context is gone before the pixels are.
    unsafe {
        let space = CGColorSpace::new_device_rgb()?;
        let data = rgba.as_mut_ptr().cast();
        let context = CGBitmapContextCreate(data, width, height, 8, width * 4, Some(&space), info)?;
        let all = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width as f64, height as f64));
        CGContext::draw_image(Some(&context), all, Some(&image));
    }
    for p in rgba.chunks_exact_mut(4).filter(|p| !matches!(p[3], 0 | 255)) {
        let a = u32::from(p[3]);
        p[..3].iter_mut().for_each(|c| *c = (u32::from(*c) * 255 / a).min(255) as u8);
    }
    Some(Image { width, height, rgba })
}

/// Makes a picture half as large.
fn half(i: &Image) -> Image {
    let (width, height) = (i.width.div_ceil(2), i.height.div_ceil(2));
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let of = |dx: usize, dy: usize| {
                let (x, y) = ((x * 2 + dx).min(i.width - 1), (y * 2 + dy).min(i.height - 1));
                &i.rgba[(y * i.width + x) * 4..][..4]
            };
            let four = [of(0, 0), of(1, 0), of(0, 1), of(1, 1)];
            rgba.extend((0..4).map(|c| (four.iter().map(|p| u32::from(p[c])).sum::<u32>() / 4) as u8));
        }
    }
    Image { width, height, rgba }
}

fn union(a: CGRect, b: CGRect) -> CGRect {
    if !(a.size.width > 0.0 && a.origin.x.is_finite()) {
        return b;
    }
    let (x, y) = (a.origin.x.min(b.origin.x), a.origin.y.min(b.origin.y));
    let right = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let top = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    CGRect::new(CGPoint::new(x, y), CGSize::new(right - x, top - y))
}

impl Backend for Fonts {
    fn font(&self, spec: &FontSpec) -> FontId {
        if let Some((_, id)) = self.specs.borrow().iter().find(|s| s.0 == *spec) {
            return *id;
        }
        let mut fonts = self.fonts.borrow_mut();
        let id = FontId(fonts.len() as u32);
        fonts.push(Rc::new(Font::new(load(spec))));
        self.specs.borrow_mut().push((spec.clone(), id));
        id
    }

    fn metrics(&self, font: FontId) -> FontMetrics {
        self.get(font).metrics
    }

    fn advance(&self, font: FontId, cluster: &str) -> f32 {
        self.fonts.borrow()[font.0 as usize].advance(cluster)
    }

    fn glyph(&self, font: FontId, cluster: &str, scale: f32, shift: u8) -> Option<Sprite> {
        let key = (font, scale.to_bits());
        let shift = shift.min(3);
        let ascii = match cluster.as_bytes() {
            [b] if *b < 128 => Some(usize::from(*b) * 4 + usize::from(shift)),
            _ => None,
        };
        if let Some(g) = self.glyphs.borrow().get(&key) {
            let known = match ascii {
                Some(i) => g.ascii[i],
                None => g.other.get(&(cluster, shift) as &dyn Pair).copied(),
            };
            if let Some(s) = known {
                return s;
            }
        }
        let sprite = self.draw(&self.get(font), cluster, scale, shift);
        let mut glyphs = self.glyphs.borrow_mut();
        let g = glyphs.entry(key).or_default();
        match ascii {
            Some(i) => g.ascii[i] = Some(sprite),
            None => drop(g.other.insert((cluster.into(), shift), sprite)),
        }
        sprite
    }

    fn image(&self, key: &str, load: &mut dyn FnMut() -> Option<Image>) -> Option<Sprite> {
        if let Some(s) = self.images.borrow().get(key) {
            return *s;
        }
        let sprite = load().filter(|i| i.width > 0 && i.height > 0).and_then(|mut i| {
            let size = [i.width as f32, i.height as f32];
            while i.width.max(i.height) > remex_ui::atlas::SIZE / 2 {
                i = half(&i);
            }
            let (w, h) = (i.width, i.height);
            // The color page holds blue first and multiplied with alpha.
            let pixels = i.rgba.chunks_exact(4).flat_map(|p| {
                let m = |c: u8| ((u32::from(c) * u32::from(p[3]) + 127) / 255) as u8;
                [m(p[2]), m(p[1]), m(p[0]), p[3]]
            });
            let uv = self.store(true, w, h, pixels.collect())?;
            Some(Sprite { uv, offset: [0.0; 2], size, colored: true })
        });
        self.images.borrow_mut().insert(key.to_owned(), sprite);
        sprite
    }

    fn decode(&self, file: &[u8]) -> Option<Image> {
        remex_theme::decode_png(file).or_else(|| decode(file))
    }

    fn generation(&self) -> u64 {
        self.generation.get()
    }
}

/// Lets borrowed text look up owned keys.
trait Pair {
    fn parts(&self) -> (&str, u8);
}

impl Pair for (Box<str>, u8) {
    fn parts(&self) -> (&str, u8) {
        (&self.0, self.1)
    }
}

impl Pair for (&str, u8) {
    fn parts(&self) -> (&str, u8) {
        *self
    }
}

impl std::hash::Hash for dyn Pair + '_ {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.parts().hash(h);
    }
}

impl PartialEq for dyn Pair + '_ {
    fn eq(&self, o: &Self) -> bool {
        self.parts() == o.parts()
    }
}

impl Eq for dyn Pair + '_ {}

impl<'a> std::borrow::Borrow<dyn Pair + 'a> for (Box<str>, u8) {
    fn borrow(&self) -> &(dyn Pair + 'a) {
        self
    }
}

/// Measures the text of a view.
pub struct ViewFont {
    fonts: Rc<Fonts>,
    id: FontId,
    line_height: f32,
}

impl ViewFont {
    pub fn new(fonts: Rc<Fonts>, s: &Settings) -> ViewFont {
        let family = remex_ui::mono_family(s);
        let size = s.float("font_size", 12.0) as f32;
        let id = fonts.font(&FontSpec { family, size, bold: false, italic: false });
        let font = fonts.get(id);
        let pad = s.float("line_padding_top", 0.0) + s.float("line_padding_bottom", 0.0);
        let m = font.metrics;
        let line_height = (m.ascent + m.descent + font.leading).ceil() + pad as f32;
        ViewFont { fonts, id, line_height: line_height.max(4.0) }
    }
}

impl Measure for ViewFont {
    fn width(&self, cluster: &str) -> f32 {
        self.fonts.advance(self.id, cluster)
    }

    fn line_height(&self) -> f32 {
        self.line_height
    }
}
