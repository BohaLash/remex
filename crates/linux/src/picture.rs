//! Reads pictures with the library of GTK, which most desktops have.

use crate::dl::library;
use remex_theme::Image;
use std::ffi::{c_int, c_void};
use std::ptr::null_mut;

type Pointer = *mut c_void;

library! {
    Pixbuf = [c"libgdk_pixbuf-2.0.so.0"];
    fn gdk_pixbuf_loader_new() -> Pointer;
    fn gdk_pixbuf_loader_write(loader: Pointer, data: *const u8, len: usize, error: *mut Pointer) -> c_int;
    fn gdk_pixbuf_loader_close(loader: Pointer, error: *mut Pointer) -> c_int;
    fn gdk_pixbuf_loader_get_pixbuf(loader: Pointer) -> Pointer;
    fn gdk_pixbuf_get_width(p: Pointer) -> c_int;
    fn gdk_pixbuf_get_height(p: Pointer) -> c_int;
    fn gdk_pixbuf_get_rowstride(p: Pointer) -> c_int;
    fn gdk_pixbuf_get_n_channels(p: Pointer) -> c_int;
    fn gdk_pixbuf_get_pixels(p: Pointer) -> *const u8;
}

library! {
    Objects = [c"libgobject-2.0.so.0"];
    fn g_object_unref(object: Pointer);
}

/// Reads a JPEG, GIF, or whatever else is installed. Movies show their first
/// picture.
pub fn decode(file: &[u8]) -> Option<Image> {
    let (p, objects) = (Pixbuf::get()?, Objects::get()?);
    // Safety: the picture belongs to the loader, which is freed at the end.
    unsafe {
        let loader = p.gdk_pixbuf_loader_new();
        // Errors are not of interest, so there is no place for them.
        let ok = p.gdk_pixbuf_loader_write(loader, file.as_ptr(), file.len(), null_mut()) != 0;
        let ok = p.gdk_pixbuf_loader_close(loader, null_mut()) != 0 && ok;
        let found = p.gdk_pixbuf_loader_get_pixbuf(loader);
        let image = (ok && !found.is_null()).then(|| {
            let (width, height) = (p.gdk_pixbuf_get_width(found), p.gdk_pixbuf_get_height(found));
            let (stride, channels) = (p.gdk_pixbuf_get_rowstride(found), p.gdk_pixbuf_get_n_channels(found));
            let pixels = p.gdk_pixbuf_get_pixels(found);
            if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) || pixels.is_null() {
                return None;
            }
            let (width, height, channels) = (width as usize, height as usize, channels as usize);
            let mut rgba = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                let row = std::slice::from_raw_parts(pixels.add(y * stride as usize), width * channels);
                let pixel = |c: &[u8]| [c[0], c[1], c[2], c.get(3).copied().unwrap_or(255)];
                rgba.extend(row.chunks_exact(channels).flat_map(pixel));
            }
            Some(Image { width, height, rgba })
        });
        objects.g_object_unref(loader);
        image.flatten()
    }
}

/// Makes a picture half as large.
pub fn half(i: &Image) -> Image {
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
