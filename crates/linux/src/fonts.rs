//! Fonts and glyph bitmaps from the libraries that all Linux desktops have:
//! Fontconfig finds fonts, FreeType draws letters, and HarfBuzz combines them.

use crate::dl::library;
use crate::picture;
use remex_config::Settings;
use remex_editor::layout::Measure;
use remex_theme::Image;
use remex_ui::atlas::{self, Atlas};
use remex_ui::{Backend, FontId, FontMetrics, FontSpec, Sprite};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_short, c_uchar, c_uint, c_ushort, c_void};
use std::ptr::{null, null_mut};
use std::rc::Rc;

type Pointer = *mut c_void;

library! {
    /// Fontconfig. Its default configuration is loaded at the first use.
    Config = [c"libfontconfig.so.1", c"libfontconfig.so"];
    fn FcPatternCreate() -> Pointer;
    fn FcPatternDestroy(p: Pointer);
    fn FcPatternAddString(p: Pointer, key: *const c_char, value: *const c_char) -> c_int;
    fn FcPatternAddInteger(p: Pointer, key: *const c_char, value: c_int) -> c_int;
    fn FcPatternAddDouble(p: Pointer, key: *const c_char, value: f64) -> c_int;
    fn FcPatternAddBool(p: Pointer, key: *const c_char, value: c_int) -> c_int;
    fn FcPatternAddCharSet(p: Pointer, key: *const c_char, value: Pointer) -> c_int;
    fn FcPatternGetString(p: Pointer, key: *const c_char, n: c_int, out: *mut *const c_char) -> c_int;
    fn FcPatternGetInteger(p: Pointer, key: *const c_char, n: c_int, out: *mut c_int) -> c_int;
    fn FcPatternGetBool(p: Pointer, key: *const c_char, n: c_int, out: *mut c_int) -> c_int;
    fn FcPatternGetMatrix(p: Pointer, key: *const c_char, n: c_int, out: *mut *const [f64; 4]) -> c_int;
    fn FcConfigSubstitute(config: Pointer, p: Pointer, kind: c_int) -> c_int;
    fn FcDefaultSubstitute(p: Pointer);
    fn FcFontMatch(config: Pointer, p: Pointer, result: *mut c_int) -> Pointer;
    fn FcCharSetCreate() -> Pointer;
    fn FcCharSetAddChar(set: Pointer, c: u32) -> c_int;
    fn FcCharSetDestroy(set: Pointer);
    fn FcObjectSetCreate() -> Pointer;
    fn FcObjectSetAdd(set: Pointer, key: *const c_char) -> c_int;
    fn FcObjectSetDestroy(set: Pointer);
    fn FcFontList(config: Pointer, p: Pointer, keys: Pointer) -> *mut FontSet;
    fn FcFontSetDestroy(set: *mut FontSet);
}

#[repr(C)]
pub struct FontSet {
    count: c_int,
    size: c_int,
    fonts: *mut Pointer,
}

library! {
    FreeType = [c"libfreetype.so.6", c"libfreetype.so"];
    fn FT_Init_FreeType(out: *mut Pointer) -> c_int;
    fn FT_New_Face(library: Pointer, file: *const c_char, index: c_long, out: *mut *mut Face) -> c_int;
    fn FT_Set_Char_Size(face: *mut Face, w: c_long, h: c_long, x: c_uint, y: c_uint) -> c_int;
    fn FT_Select_Size(face: *mut Face, index: c_int) -> c_int;
    fn FT_Get_Char_Index(face: *mut Face, c: std::ffi::c_ulong) -> c_uint;
    fn FT_Load_Glyph(face: *mut Face, glyph: c_uint, flags: i32) -> c_int;
    fn FT_Render_Glyph(slot: *mut Slot, mode: c_int) -> c_int;
    fn FT_Outline_Translate(outline: *mut Outline, x: c_long, y: c_long);
    fn FT_Outline_Transform(outline: *mut Outline, matrix: *const [c_long; 4]);
    fn FT_Outline_Embolden(outline: *mut Outline, strength: c_long) -> c_int;
    fn FT_Get_MM_Var(face: *mut Face, out: *mut *mut Axes) -> c_int;
    fn FT_Set_Var_Design_Coordinates(face: *mut Face, count: c_uint, values: *const c_long) -> c_int;
}

library! {
    HarfBuzz = [c"libharfbuzz.so.0", c"libharfbuzz.so"];
    fn hb_ft_font_create_referenced(face: *mut Face) -> Pointer;
    fn hb_font_destroy(font: Pointer);
    fn hb_buffer_create() -> Pointer;
    fn hb_buffer_destroy(buffer: Pointer);
    fn hb_buffer_add_utf8(buffer: Pointer, text: *const c_char, len: c_int, from: c_uint, count: c_int);
    fn hb_buffer_guess_segment_properties(buffer: Pointer);
    fn hb_shape(font: Pointer, buffer: Pointer, features: Pointer, count: c_uint);
    fn hb_buffer_get_glyph_infos(buffer: Pointer, count: *mut c_uint) -> *const [u32; 5];
    fn hb_buffer_get_glyph_positions(buffer: Pointer, count: *mut c_uint) -> *const [i32; 5];
}

library! {
    /// Only draws glyphs with gradients, which FreeType leaves to others.
    Cairo = [c"libcairo.so.2"];
    fn cairo_ft_font_face_create_for_ft_face(face: *mut Face, flags: c_int) -> Pointer;
    fn cairo_font_face_destroy(face: Pointer);
    fn cairo_image_surface_create_for_data(data: *mut u8, format: c_int, w: c_int, h: c_int, stride: c_int) -> Pointer;
    fn cairo_surface_flush(surface: Pointer);
    fn cairo_surface_destroy(surface: Pointer);
    fn cairo_create(surface: Pointer) -> Pointer;
    fn cairo_destroy(cairo: Pointer);
    fn cairo_set_font_face(cairo: Pointer, face: Pointer);
    fn cairo_set_font_size(cairo: Pointer, size: f64);
    fn cairo_show_glyphs(cairo: Pointer, glyphs: *const CairoGlyph, count: c_int);
}

#[repr(C)]
pub struct CairoGlyph {
    index: std::ffi::c_ulong,
    x: f64,
    y: f64,
}

// These begin like the structs of FreeType.

#[repr(C)]
pub struct Generic {
    data: Pointer,
    finalizer: Pointer,
}

#[repr(C)]
pub struct Face {
    faces: c_long,
    index: c_long,
    flags: c_long,
    style: c_long,
    glyphs: c_long,
    family: *const c_char,
    style_name: *const c_char,
    fixed_sizes: c_int,
    sizes: *const FixedSize,
    charmaps: c_int,
    charmap_list: Pointer,
    generic: Generic,
    bounds: [c_long; 4],
    units: c_ushort,
    ascender: c_short,
    descender: c_short,
    height: c_short,
    max_advance: [c_short; 2],
    underline: [c_short; 2],
    slot: *mut Slot,
}

#[repr(C)]
pub struct FixedSize {
    height: c_short,
    width: c_short,
    size: c_long,
    x_ppem: c_long,
    y_ppem: c_long,
}

#[repr(C)]
pub struct Slot {
    library: Pointer,
    face: Pointer,
    next: Pointer,
    index: c_uint,
    generic: Generic,
    /// Width, height, left, top and advance, and the same for vertical text.
    metrics: [c_long; 8],
    linear: [c_long; 2],
    advance: [c_long; 2],
    format: c_uint,
    bitmap: Bitmap,
    left: c_int,
    top: c_int,
    outline: Outline,
}

#[repr(C)]
pub struct Bitmap {
    rows: c_uint,
    width: c_uint,
    pitch: c_int,
    buffer: *const u8,
    grays: c_ushort,
    mode: c_uchar,
    palette_mode: c_uchar,
    palette: Pointer,
}

#[repr(C)]
pub struct Outline {
    contours: c_short,
    points: c_short,
    places: Pointer,
    tags: Pointer,
    ends: Pointer,
    flags: c_int,
}

#[repr(C)]
pub struct Axes {
    count: c_uint,
    designs: c_uint,
    styles: c_uint,
    axis: *const Axis,
    style: Pointer,
}

#[repr(C)]
pub struct Axis {
    name: *const c_char,
    minimum: c_long,
    default: c_long,
    maximum: c_long,
    tag: std::ffi::c_ulong,
    string: c_uint,
}

const SCALABLE: c_long = 1;
const OUTLINE: c_uint = u32::from_be_bytes(*b"outl");
const NO_SCALE: i32 = 1;
const NO_HINTING: i32 = 1 << 1;
const COLOR: i32 = 1 << 20;
const TARGET_NORMAL: i32 = 0;
const TARGET_LIGHT: i32 = 1 << 16;

/// A font file as it was found, with what has to be done to its letters.
struct Loaded {
    face: *mut Face,
    /// The size that was set last, times 64.
    size: Cell<c_long>,
    /// The picture size of a font that only has pictures.
    fixed: Option<f32>,
    embolden: bool,
    matrix: Option<[c_long; 4]>,
    flags: i32,
    shaper: Cell<Option<Pointer>>,
}

struct Font {
    spec: FontSpec,
    main: Rc<Loaded>,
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

pub struct Fonts {
    pub atlas: Atlas,
    library: Pointer,
    /// The fonts of the desktop for its interface and for text of equal width.
    system: RefCell<[Option<String>; 2]>,
    /// Open files, by what tells them apart.
    files: RefCell<HashMap<String, Rc<Loaded>>>,
    /// Fonts for characters that the usual one does not have.
    others: RefCell<HashMap<(char, bool, bool, bool), Option<Rc<Loaded>>>>,
    fonts: RefCell<Vec<Rc<Font>>>,
    specs: RefCell<Vec<(FontSpec, FontId)>>,
    glyphs: RefCell<HashMap<(FontId, u32), Glyphs>>,
    images: RefCell<HashMap<String, Option<Sprite>>>,
    generation: Cell<u64>,
}

/// A glyph of a shaped cluster, with its place in parts of 64 of a pixel.
struct Shaped {
    index: c_uint,
    x: i32,
    y: i32,
}

/// Runs code with a pattern for Fontconfig.
fn with_pattern<T>(c: &Config, f: impl FnOnce(Pointer) -> T) -> T {
    unsafe {
        let p = c.FcPatternCreate();
        let out = f(p);
        c.FcPatternDestroy(p);
        out
    }
}

fn string(c: &Config, p: Pointer, key: &CStr, n: c_int) -> Option<String> {
    let mut out = null();
    // Safety: the text belongs to the pattern, and is copied.
    unsafe {
        let ok = c.FcPatternGetString(p, key.as_ptr(), n, &mut out) == 0;
        ok.then(|| CStr::from_ptr(out).to_string_lossy().into_owned())
    }
}

fn integer(c: &Config, p: Pointer, key: &CStr) -> Option<c_int> {
    let mut out = 0;
    (unsafe { c.FcPatternGetInteger(p, key.as_ptr(), 0, &mut out) } == 0).then_some(out)
}

fn boolean(c: &Config, p: Pointer, key: &CStr) -> Option<bool> {
    let mut out = 0;
    (unsafe { c.FcPatternGetBool(p, key.as_ptr(), 0, &mut out) } == 0).then_some(out != 0)
}

/// Families of text with letters of equal width, for the choice of a font.
pub fn monospaced_families() -> Vec<String> {
    let Some(c) = Config::get() else { return vec![] };
    let mut out = vec![];
    with_pattern(c, |p| unsafe {
        let keys = c.FcObjectSetCreate();
        for k in [c"family", c"spacing", c"color"] {
            c.FcObjectSetAdd(keys, k.as_ptr());
        }
        let list = c.FcFontList(null_mut(), p, keys);
        if !list.is_null() {
            for i in 0..(*list).count as usize {
                let f = *(*list).fonts.add(i);
                // 90 is for two widths, 100 for one.
                if integer(c, f, c"spacing").is_some_and(|s| s >= 90) && boolean(c, f, c"color") != Some(true)
                {
                    out.extend(string(c, f, c"family", 0));
                }
            }
            c.FcFontSetDestroy(list);
        }
        c.FcObjectSetDestroy(keys);
    });
    out.sort_by_key(|n| n.to_lowercase());
    out.dedup();
    out
}

/// Pictures instead of letters, as most fonts for text draw none of these.
fn is_emoji(cluster: &str) -> bool {
    let first = cluster.chars().next().unwrap_or(' ');
    cluster.contains('\u{FE0F}')
        || !cluster.contains('\u{FE0E}')
            && matches!(first as u32, 0x1F1E6..=0x1F1FF | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB | 0x1F900..=0x1FAFF
                | 0x231A | 0x231B | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD | 0x25FE | 0x2614 | 0x2615
                | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 | 0x26AA | 0x26AB | 0x26BD | 0x26BE | 0x26C4 | 0x26C5
                | 0x26CE | 0x26D4 | 0x26EA | 0x26F2 | 0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705 | 0x270A | 0x270B
                | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B
                | 0x2B1C | 0x2B50 | 0x2B55)
}

impl Loaded {
    /// Opens the file that a pattern found.
    fn open(library: Pointer, c: &Config, found: Pointer) -> Option<Loaded> {
        let ft = FreeType::get()?;
        let file = CString::new(string(c, found, c"file", 0)?).ok()?;
        let index = integer(c, found, c"index").unwrap_or(0);
        let mut face = null_mut();
        // Safety: the name ends with a zero, and the face is checked before use.
        unsafe {
            if ft.FT_New_Face(library, file.as_ptr(), c_long::from(index), &mut face) != 0 || face.is_null() {
                return None;
            }
            if let Some(v) = string(c, found, c"fontvariations", 0) {
                vary(ft, face, &v);
            }
            let scalable = (*face).flags & SCALABLE != 0;
            let sizes = (*face).fixed_sizes as usize;
            let mut fixed = None;
            if !scalable && sizes > 0 {
                let list = std::slice::from_raw_parts((*face).sizes, sizes);
                let (i, best) = list.iter().enumerate().max_by_key(|s| s.1.y_ppem)?;
                ft.FT_Select_Size(face, i as c_int);
                fixed = Some(best.y_ppem as f32 / 64.0);
            }
            let mut m = null();
            let matrix = c.FcPatternGetMatrix(found, c"matrix".as_ptr(), 0, &mut m) == 0 && !m.is_null();
            let matrix = matrix.then(|| (*m).map(|v| (v * 65536.0) as c_long));
            // How much letters are fitted to the pixels: nothing, only in height,
            // or as the font wants it.
            let style = integer(c, found, c"hintstyle").unwrap_or(1);
            let hinted = boolean(c, found, c"hinting").unwrap_or(true) && style > 0;
            let flags = match (hinted, style) {
                (false, _) => NO_HINTING,
                (_, 1) => TARGET_LIGHT,
                // Whole hinting changes widths, which places between pixels do
                // not go with.
                _ => TARGET_LIGHT,
            };
            Some(Loaded {
                face,
                size: Cell::new(0),
                fixed,
                embolden: boolean(c, found, c"embolden").unwrap_or(false),
                matrix: matrix.filter(|m| *m != [65536, 0, 0, 65536]),
                flags,
                shaper: Cell::new(None),
            })
        }
    }

    /// Chooses the size in pixels. Returns by how much pictures of a fixed size
    /// have to be scaled.
    fn set_size(&self, pixels: f32) -> f32 {
        if let Some(own) = self.fixed {
            return pixels / own;
        }
        let size = (pixels * 64.0).round().max(1.0) as c_long;
        if self.size.replace(size) != size
            && let Some(ft) = FreeType::get()
        {
            unsafe { ft.FT_Set_Char_Size(self.face, 0, size, 72, 72) };
            // The shaper has the old size.
            self.drop_shaper();
        }
        1.0
    }

    fn drop_shaper(&self) {
        if let Some((s, hb)) = self.shaper.take().zip(HarfBuzz::get()) {
            unsafe { hb.hb_font_destroy(s) };
        }
    }

    fn glyph_index(&self, c: char) -> c_uint {
        FreeType::get().map_or(0, |ft| unsafe { ft.FT_Get_Char_Index(self.face, (c as u32).into()) })
    }

    /// The width of a glyph for a size of one, whatever the pixels are.
    fn width(&self, glyph: c_uint) -> f32 {
        let Some(ft) = FreeType::get() else { return 0.5 };
        // Safety: the slot is there while the face is.
        unsafe {
            if let Some(own) = self.fixed {
                ft.FT_Load_Glyph(self.face, glyph, COLOR);
                return (*(*self.face).slot).metrics[4] as f32 / 64.0 / own;
            }
            if ft.FT_Load_Glyph(self.face, glyph, NO_SCALE) != 0 {
                return 0.5;
            }
            let units = f32::from((*self.face).units.max(1));
            let slope = self.embolden.then_some(1.0 / 32.0).unwrap_or(0.0);
            (*(*self.face).slot).metrics[4] as f32 / units + if self.is_mono() { 0.0 } else { slope }
        }
    }

    fn is_mono(&self) -> bool {
        unsafe { (*self.face).flags & 4 != 0 }
    }

    /// Finds the glyphs of a cluster and their places, for the size that is set.
    fn shape(&self, cluster: &str) -> (Vec<Shaped>, i32) {
        let plain = || {
            // Marks go over the character before them.
            let (mut x, mut last, mut list) = (0, 0, vec![]);
            for c in cluster.chars().filter(|c| !is_invisible(*c)) {
                let index = self.glyph_index(c);
                if !matches!(c, '\u{300}'..='\u{36F}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}') {
                    last = x;
                    x += (self.width(index) * self.size.get() as f32).round() as i32;
                }
                list.push(Shaped { index, x: last, y: 0 });
            }
            (list, x)
        };
        let Some(hb) = HarfBuzz::get() else { return plain() };
        // Safety: the buffer has what it is asked for, and is freed at the end.
        unsafe {
            let font = self.shaper.take().unwrap_or_else(|| hb.hb_ft_font_create_referenced(self.face));
            self.shaper.set(Some(font));
            let b = hb.hb_buffer_create();
            hb.hb_buffer_add_utf8(
                b,
                cluster.as_ptr().cast(),
                cluster.len() as c_int,
                0,
                cluster.len() as c_int,
            );
            hb.hb_buffer_guess_segment_properties(b);
            hb.hb_shape(font, b, null_mut(), 0);
            let mut n = 0;
            let infos = hb.hb_buffer_get_glyph_infos(b, &mut n);
            let places = hb.hb_buffer_get_glyph_positions(b, &mut n);
            let (mut x, mut y, mut out) = (0, 0, vec![]);
            for i in 0..n as usize {
                let (info, place) = (*infos.add(i), *places.add(i));
                out.push(Shaped { index: info[0], x: x + place[2], y: y + place[3] });
                (x, y) = (x + place[0], y + place[1]);
            }
            hb.hb_buffer_destroy(b);
            (out, x)
        }
    }

    /// Does the font have all of what makes up a cluster?
    fn has(&self, cluster: &str) -> bool {
        cluster.chars().all(|c| is_invisible(c) || self.glyph_index(c) != 0)
    }
}

fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}')
}

/// Chooses a style of a font that has many in one file, from a text such as
/// `wght=700,wdth=100`.
unsafe fn vary(ft: &FreeType, face: *mut Face, wanted: &str) {
    let mut axes = null_mut();
    unsafe {
        if ft.FT_Get_MM_Var(face, &mut axes) != 0 || axes.is_null() {
            return;
        }
        let list = std::slice::from_raw_parts((*axes).axis, (*axes).count as usize);
        let value = |a: &Axis| {
            let tag = (a.tag as u32).to_be_bytes();
            let own = wanted.split(',').filter_map(|p| p.split_once('='));
            let own =
                own.filter(|(k, _)| k.trim().as_bytes() == tag).filter_map(|(_, v)| v.trim().parse().ok());
            own.last().map_or(a.default, |v: f64| (v * 65536.0) as c_long)
        };
        let values: Vec<c_long> = list.iter().map(value).collect();
        ft.FT_Set_Var_Design_Coordinates(face, values.len() as c_uint, values.as_ptr());
        // FreeType wants the list back with a function that old versions do not
        // have. There are only a few of these small lists.
    }
}

/// A bitmap with its place relative to the pen, and whether it has colors.
struct Drawn {
    left: i32,
    top: i32,
    w: usize,
    h: usize,
    pixels: Vec<u8>,
}

impl Loaded {
    /// Draws one glyph. What has colors has four bytes for each pixel.
    fn draw(&self, glyph: c_uint, (dx, dy): (i32, i32), scaled: f32) -> Option<(Drawn, bool)> {
        let ft = FreeType::get()?;
        // Safety: the slot and its bitmap are there until the next glyph.
        unsafe {
            if ft.FT_Load_Glyph(self.face, glyph, self.flags | COLOR) != 0 {
                return None;
            }
            let slot = &mut *(*self.face).slot;
            if slot.format == OUTLINE {
                if slot.outline.points == 0 && (*self.face).flags & (1 << 14) != 0 {
                    return self.draw_gradients(glyph, dx).map(|d| (d, true));
                }
                if let Some(m) = &self.matrix {
                    ft.FT_Outline_Transform(&mut slot.outline, m);
                }
                if self.embolden {
                    ft.FT_Outline_Embolden(&mut slot.outline, self.size.get() / 32);
                }
                ft.FT_Outline_Translate(&mut slot.outline, dx.into(), dy.into());
                if ft.FT_Render_Glyph(slot, TARGET_NORMAL) != 0 {
                    return None;
                }
            }
            let b = &slot.bitmap;
            let (w, h) = (b.width as usize, b.rows as usize);
            if w == 0 || h == 0 || b.buffer.is_null() {
                return None;
            }
            let colored = b.mode == 7;
            let bytes = if colored { 4 } else { 1 };
            if !matches!(b.mode, 1 | 2 | 7) {
                return None;
            }
            let mut pixels = Vec::with_capacity(w * h * bytes);
            for y in 0..h {
                let row = b.buffer.offset(y as isize * b.pitch as isize);
                match b.mode {
                    // One bit for each pixel, as in old fonts.
                    1 => pixels.extend(
                        (0..w).map(|x| if *row.add(x / 8) >> (7 - x % 8) & 1 != 0 { 255 } else { 0 }),
                    ),
                    _ => pixels.extend_from_slice(std::slice::from_raw_parts(row, w * bytes)),
                }
            }
            let d = Drawn { left: slot.left, top: slot.top, w, h, pixels };
            Some((if scaled == 1.0 { d } else { shrink(&d, scaled, bytes) }, colored))
        }
    }

    /// Glyphs that are made of colors flowing into each other.
    unsafe fn draw_gradients(&self, glyph: c_uint, dx: i32) -> Option<Drawn> {
        let c = Cairo::get()?;
        let size = self.size.get() as f64 / 64.0;
        let (left, top) = ((-size * 0.25).floor(), (size * 1.25).ceil());
        let (w, h) = ((size * 1.75).ceil() as usize, (size * 1.75).ceil() as usize);
        let mut pixels = vec![0u8; w * h * 4];
        unsafe {
            let surface = c.cairo_image_surface_create_for_data(
                pixels.as_mut_ptr(),
                0,
                w as c_int,
                h as c_int,
                (w * 4) as c_int,
            );
            let cairo = c.cairo_create(surface);
            let face = c.cairo_ft_font_face_create_for_ft_face(self.face, COLOR);
            c.cairo_set_font_face(cairo, face);
            c.cairo_set_font_size(cairo, size);
            let g = CairoGlyph { index: glyph.into(), x: f64::from(dx) / 64.0 - left, y: top };
            c.cairo_show_glyphs(cairo, &g, 1);
            c.cairo_surface_flush(surface);
            c.cairo_destroy(cairo);
            c.cairo_surface_destroy(surface);
            c.cairo_font_face_destroy(face);
        }
        // Cairo sets a size of its own.
        self.size.set(0);
        pixels.iter().any(|p| *p != 0).then_some(Drawn { left: left as i32, top: top as i32, w, h, pixels })
    }
}

/// Scales a picture, each new pixel being the mean of those that it covers.
fn shrink(d: &Drawn, by: f32, bytes: usize) -> Drawn {
    let (w, h) = (((d.w as f32 * by).round() as usize).max(1), ((d.h as f32 * by).round() as usize).max(1));
    let mut pixels = Vec::with_capacity(w * h * bytes);
    let part = |i: usize, n: usize, all: usize| {
        let from = i * all / n;
        from..((i + 1) * all).div_ceil(n).clamp(from + 1, all.max(from + 1))
    };
    for y in 0..h {
        for x in 0..w {
            let (xs, ys) = (part(x, w, d.w), part(y, h, d.h));
            let count = (xs.len() * ys.len()) as u32;
            for b in 0..bytes {
                let of_row = |y: usize| {
                    xs.clone().map(|x| u32::from(d.pixels[(y * d.w + x) * bytes + b])).sum::<u32>()
                };
                pixels.push((ys.clone().map(of_row).sum::<u32>() / count) as u8);
            }
        }
    }
    let place = |v: i32| (v as f32 * by).round() as i32;
    Drawn { left: place(d.left), top: place(d.top), w, h, pixels }
}

/// Puts several bitmaps into one.
fn join(parts: Vec<(Drawn, bool)>) -> Option<(Drawn, bool)> {
    if parts.len() < 2 {
        return parts.into_iter().next();
    }
    let colored = parts.iter().any(|p| p.1);
    let left = parts.iter().map(|p| p.0.left).min()?;
    let top = parts.iter().map(|p| p.0.top).max()?;
    let right = parts.iter().map(|p| p.0.left + p.0.w as i32).max()?;
    let bottom = parts.iter().map(|p| p.0.top - p.0.h as i32).min()?;
    let (w, h, bytes) = ((right - left) as usize, (top - bottom) as usize, if colored { 4 } else { 1 });
    let mut pixels = vec![0u8; w * h * bytes];
    // Parts without colors would need the color of the text, so they are left out.
    for (d, _) in parts.iter().filter(|p| p.1 == colored) {
        let (dx, dy) = ((d.left - left) as usize, (top - d.top) as usize);
        for y in 0..d.h {
            for x in 0..d.w * bytes {
                let to = &mut pixels[((dy + y) * w + dx) * bytes + x];
                *to = to.saturating_add(d.pixels[y * d.w * bytes + x]);
            }
        }
    }
    Some((Drawn { left, top, w, h, pixels }, colored))
}

impl Fonts {
    /// Fails if the system does not have what draws fonts.
    pub fn new(system: [Option<String>; 2]) -> Result<Fonts, String> {
        Config::get().ok_or("the library libfontconfig.so.1 is missing")?;
        let ft = FreeType::get().ok_or("the library libfreetype.so.6 is missing")?;
        let mut library = null_mut();
        if unsafe { ft.FT_Init_FreeType(&mut library) } != 0 {
            return Err("FreeType does not start".into());
        }
        let f = Fonts {
            atlas: Atlas::default(),
            library,
            system: RefCell::new(system),
            files: RefCell::default(),
            others: RefCell::default(),
            fonts: RefCell::default(),
            specs: RefCell::default(),
            glyphs: RefCell::default(),
            images: RefCell::default(),
            generation: Cell::new(0),
        };
        match f.find(["sans-serif"; 2], false, false, None) {
            Some(_) => Ok(f),
            None => Err("there are no fonts".into()),
        }
    }

    /// Opens a font that will be needed soon.
    pub fn prepare(&self, spec: &FontSpec) {
        self.font(spec);
    }

    /// The first fonts that were asked for.
    pub fn in_use(&self, most: usize) -> Vec<FontSpec> {
        self.fonts.borrow().iter().take(most).map(|f| f.spec.clone()).collect()
    }

    /// Uses other fonts of the desktop from now on. Returns whether they are
    /// other ones. Measures that were made before are wrong then.
    pub fn set_system(&self, system: [Option<String>; 2]) -> bool {
        if *self.system.borrow() == system {
            return false;
        }
        self.system.replace(system);
        let mut fonts = self.fonts.borrow_mut();
        for f in fonts.iter_mut() {
            *f = Rc::new(self.load(&f.spec));
        }
        self.empty();
        true
    }

    /// Opens a font, or takes the one that is open already.
    fn find(
        &self,
        [family, otherwise]: [&str; 2],
        bold: bool,
        italic: bool,
        cluster: Option<&str>,
    ) -> Option<Rc<Loaded>> {
        let c = Config::get()?;
        with_pattern(c, |p| unsafe {
            let picture = cluster.is_some_and(is_emoji);
            for name in [if picture { "emoji" } else { family }, otherwise] {
                let name = CString::new(name).ok()?;
                c.FcPatternAddString(p, c"family".as_ptr(), name.as_ptr());
            }
            c.FcPatternAddInteger(p, c"weight".as_ptr(), if bold { 200 } else { 80 });
            c.FcPatternAddInteger(p, c"slant".as_ptr(), if italic { 100 } else { 0 });
            c.FcPatternAddDouble(p, c"pixelsize".as_ptr(), 13.0);
            if picture {
                c.FcPatternAddBool(p, c"color".as_ptr(), 1);
            } else {
                c.FcPatternAddBool(p, c"scalable".as_ptr(), 1);
            }
            if let Some(cluster) = cluster {
                let set = c.FcCharSetCreate();
                for ch in cluster.chars().filter(|c| !matches!(c, '\u{200D}' | '\u{FE00}'..='\u{FE0F}')) {
                    c.FcCharSetAddChar(set, ch as u32);
                }
                c.FcPatternAddCharSet(p, c"charset".as_ptr(), set);
                c.FcCharSetDestroy(set);
            }
            c.FcConfigSubstitute(null_mut(), p, 0);
            c.FcDefaultSubstitute(p);
            let mut result = 0;
            let found = c.FcFontMatch(null_mut(), p, &mut result);
            if found.is_null() {
                return None;
            }
            let key = format!(
                "{}\n{:?}\n{:?}\n{:?}\n{bold}{italic}",
                string(c, found, c"file", 0).unwrap_or_default(),
                integer(c, found, c"index"),
                string(c, found, c"fontvariations", 0),
                boolean(c, found, c"embolden"),
            );
            let known = self.files.borrow().get(&key).cloned();
            let font = known.or_else(|| {
                let new = Rc::new(Loaded::open(self.library, c, found)?);
                self.files.borrow_mut().insert(key, new.clone());
                Some(new)
            });
            c.FcPatternDestroy(found);
            font
        })
    }

    fn load(&self, spec: &FontSpec) -> Font {
        let system = self.system.borrow();
        let family = match spec.family.as_str() {
            "" | "system" => [system[0].as_deref().unwrap_or("sans-serif"), "sans-serif"],
            "monospace" => [system[1].as_deref().unwrap_or("monospace"), "monospace"],
            name => [name, "monospace"],
        };
        let main = self.find(family, spec.bold, spec.italic, None);
        let main =
            main.or_else(|| self.find(["sans-serif"; 2], false, false, None)).expect("one was found before");
        // Safety: the face is open.
        let (units, up, down, height) = unsafe {
            let f = &*main.face;
            (f32::from(f.units.max(1)), f32::from(f.ascender), f32::from(-f.descender), f32::from(f.height))
        };
        let share = |v: f32| v / units * spec.size;
        let metrics = FontMetrics { ascent: share(up), descent: share(down) };
        let leading = share(height - up - down).max(0.0);
        let ascii = std::array::from_fn(|i| match i {
            32..127 => main.width(main.glyph_index(i as u8 as char)) * spec.size,
            _ => 0.0,
        });
        Font { spec: spec.clone(), main, metrics, leading, ascii, wide: RefCell::default() }
    }

    fn get(&self, id: FontId) -> Rc<Font> {
        self.fonts.borrow()[id.0 as usize].clone()
    }

    /// The font that draws a cluster: the usual one, or one that has it.
    fn font_for(&self, font: &Font, cluster: &str) -> Rc<Loaded> {
        let first = cluster.chars().next().unwrap_or(' ');
        if first.is_ascii() && cluster.len() == 1 || !is_emoji(cluster) && font.main.has(cluster) {
            return font.main.clone();
        }
        let key = (first, font.spec.bold, font.spec.italic, is_emoji(cluster));
        let known = self.others.borrow().get(&key).cloned();
        let other = known.unwrap_or_else(|| {
            let one = first.to_string();
            let wanted = if key.3 { cluster } else { &one[..] };
            let found =
                self.find([&font.spec.family, "monospace"], font.spec.bold, font.spec.italic, Some(wanted));
            let found = found.filter(|f| f.glyph_index(first) != 0);
            self.others.borrow_mut().insert(key, found.clone());
            found
        });
        other.unwrap_or_else(|| font.main.clone())
    }

    fn measure(&self, font: &Font, cluster: &str) -> f32 {
        if let Some(w) = font.wide.borrow().get(cluster) {
            return *w;
        }
        let f = self.font_for(font, cluster);
        let mut chars = cluster.chars();
        let w = match (chars.next(), chars.next()) {
            (Some(c), None) => f.width(f.glyph_index(c)) * font.spec.size,
            // Large, so that rounding does not matter.
            _ => {
                let scaled = f.set_size(256.0);
                f.shape(cluster).1 as f32 / 64.0 * scaled * font.spec.size / 256.0
            }
        };
        font.wide.borrow_mut().insert(cluster.into(), w);
        w
    }

    /// Forgets all bitmaps.
    fn empty(&self) {
        self.atlas.clear();
        self.generation.set(self.generation.get() + 1);
        self.glyphs.borrow_mut().clear();
        self.images.borrow_mut().clear();
    }

    /// Adds a bitmap. A full atlas is emptied, and everything drawn again.
    fn store(&self, colored: bool, w: usize, h: usize, pixels: Vec<u8>) -> Option<[f32; 4]> {
        if self.atlas.heights()[usize::from(colored)] < atlas::SIZE
            && let Some(uv) = self.atlas.add(colored, w, h, pixels.clone())
        {
            return Some(uv);
        }
        if let Some(uv) = self.atlas.add(colored, w, h, pixels.clone()) {
            return Some(uv);
        }
        self.empty();
        self.atlas.add(colored, w, h, pixels)
    }

    fn draw(&self, font: &Font, cluster: &str, scale: f32, shift: u8) -> Option<Sprite> {
        let f = self.font_for(font, cluster);
        let scaled = f.set_size(font.spec.size * scale);
        let mut chars = cluster.chars();
        let (glyphs, _) = match (chars.next(), chars.next()) {
            (Some(c), None) => (vec![Shaped { index: f.glyph_index(c), x: 0, y: 0 }], 0),
            _ => f.shape(cluster),
        };
        let shift = i32::from(shift) * 16;
        let parts = glyphs.iter().filter_map(|g| f.draw(g.index, (g.x + shift, g.y), scaled));
        let (d, colored) = join(parts.collect())?;
        if d.w > 512 || d.h > 512 {
            return None;
        }
        let uv = self.store(colored, d.w, d.h, d.pixels)?;
        Some(Sprite { uv, offset: [d.left as f32, -d.top as f32], size: [d.w as f32, d.h as f32], colored })
    }
}

impl Backend for Fonts {
    fn font(&self, spec: &FontSpec) -> FontId {
        if let Some((_, id)) = self.specs.borrow().iter().find(|s| s.0 == *spec) {
            return *id;
        }
        let font = Rc::new(self.load(spec));
        let mut fonts = self.fonts.borrow_mut();
        let id = FontId(fonts.len() as u32);
        fonts.push(font);
        self.specs.borrow_mut().push((spec.clone(), id));
        id
    }

    fn metrics(&self, font: FontId) -> FontMetrics {
        self.fonts.borrow()[font.0 as usize].metrics
    }

    fn advance(&self, font: FontId, cluster: &str) -> f32 {
        if let [b] = cluster.as_bytes()
            && *b < 128
        {
            return self.fonts.borrow()[font.0 as usize].ascii[usize::from(*b)];
        }
        self.measure(&self.get(font), cluster)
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
            while i.width.max(i.height) > atlas::SIZE / 2 {
                i = picture::half(&i);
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
        remex_theme::decode_png(file).or_else(|| picture::decode(file))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn font(family: &str, bold: bool) -> FontSpec {
        FontSpec { family: family.into(), size: 13.0, bold, italic: false }
    }

    #[test]
    fn letters_have_bitmaps() {
        let f = Fonts::new([None, None]).unwrap();
        let mono = f.font(&font("monospace", false));
        let wide = f.advance(mono, "W");
        assert!(wide > 5.0 && wide == f.advance(mono, "i") && wide == f.advance(mono, " "));
        let a = f.glyph(mono, "a", 1.0, 0).unwrap();
        assert!(!a.colored && a.size[0] >= 5.0 && a.offset[1] < 0.0, "{a:?}");
        assert!(f.glyph(mono, "a", 2.0, 0).unwrap().size[1] > a.size[1] * 1.5);
        assert!(f.glyph(mono, " ", 1.0, 0).is_none());
        // Letters with marks are one bitmap.
        let e = f.glyph(mono, "e\u{301}", 2.0, 0).unwrap();
        assert!(e.size[1] > f.glyph(mono, "e", 2.0, 0).unwrap().size[1]);
        assert!((f.advance(mono, "e\u{301}") - wide).abs() < 0.2);
        let ui = f.font(&font("", true));
        assert!(ui != mono && f.advance(ui, "W") > f.advance(ui, "i"));
        assert_eq!(f.font(&font("monospace", false)), mono);
    }

    #[test]
    fn other_fonts_of_the_desktop() {
        let f = Fonts::new([None, None]).unwrap();
        let id = f.font(&font("", false));
        assert!(!f.set_system([None, None]));
        let before = f.advance(id, "i");
        assert!(f.set_system([Some("monospace".into()), None]));
        assert!(f.advance(id, "i") == f.advance(id, "W") && f.advance(id, "i") != before);
        assert_eq!(f.generation(), 1);
    }

    #[test]
    fn pictures_become_smaller() {
        let d = Drawn { left: 4, top: 8, w: 4, h: 2, pixels: vec![0, 100, 200, 200, 100, 200, 0, 0] };
        let s = shrink(&d, 0.5, 1);
        assert_eq!((s.left, s.top, s.w, s.h, s.pixels), (2, 4, 2, 1, vec![100, 100]));
    }
}
