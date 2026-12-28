//! Puts a document on the screen.

use super::css::{Link, Sides};
use super::{Doc, Shape};
use crate::paint::{Painter, clusters};
use crate::scene::Rect;
use remex_theme::{Color, Image};
use std::rc::Rc;

/// The natural size of a picture: a file of a package or of the disk, or
/// `data:` in base64.
pub fn picture_size(p: &Painter, source: &str) -> Option<(f32, f32)> {
    match own(source) {
        true => p.picture_size(source, &mut || load(p, source)),
        false => p.texture_size(resource(source)),
    }
}

/// Is it not from a package?
fn own(source: &str) -> bool {
    source.starts_with("data:") || source.starts_with("file:")
}

fn resource(source: &str) -> &str {
    source.strip_prefix("res://").unwrap_or(source)
}

fn load(p: &Painter, source: &str) -> Option<Image> {
    let bytes = match source.strip_prefix("file://") {
        Some(path) => {
            let path = remex_config::percent_decode(path);
            // Others, such as devices, may never end.
            std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
            std::fs::read(path).ok()?
        }
        None => base64(source.split_once("base64,")?.1),
    };
    p.backend.decode(&bytes)
}

fn base64(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut bits, mut have) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        bits = bits << 6 | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

/// Draws a document and returns where its links are.
pub fn draw(p: &mut Painter, doc: &Doc, x: f32, y: f32) -> Vec<(Rect, Rc<Link>)> {
    let mut links = Vec::new();
    draw_into(p, doc, x, y, &mut links);
    links
}

fn draw_into(p: &mut Painter, doc: &Doc, x: f32, y: f32, links: &mut Vec<(Rect, Rc<Link>)>) {
    let clip = p.clip();
    let place = |r: &Rect| {
        let r = Rect::new(x + r.x, y + r.y, r.w, r.h);
        (r.bottom() >= clip.y && r.y <= clip.bottom()).then_some(r)
    };
    for s in &doc.shapes {
        if let Some(r) = place(&s.r).filter(|r| r.w > 0.0 && r.h > 0.0) {
            shape(p, s, r);
        }
    }
    for b in &doc.boxes {
        if place(&Rect::new(b.x, b.y, b.doc.width, b.doc.height)).is_some() {
            draw_into(p, &b.doc, x + b.x, y + b.y, links);
        }
    }
    for i in &doc.pictures {
        let Some(r) = place(&i.r) else { continue };
        match own(&i.source) {
            true => {
                let sprite = p.backend.image(&i.source, &mut || load(p, &i.source));
                p.sprite(sprite, r);
            }
            false => p.stretched(resource(&i.source), r),
        }
        links.extend(i.link.clone().map(|l| (r, l)));
    }
    for d in &doc.pieces {
        let Some(r) = place(&d.r) else { continue };
        let (mut at, baseline) = (r.x, y + d.baseline);
        for c in clusters(&d.text) {
            p.glyph(d.font, c, at, baseline, d.color);
            at += p.backend.advance(d.font, c);
        }
        if d.underline {
            p.rect(Rect::new(r.x, baseline + 2.0, r.w, 1.0), d.color.fade(0.6));
        }
        if d.strike {
            let up = p.backend.metrics(d.font).ascent * 0.35;
            p.rect(Rect::new(r.x, (baseline - up).round(), r.w, 1.0), d.color);
        }
        links.extend(d.link.clone().map(|l| (r, l)));
    }
}

/// Corners as bits for [`Painter::corners`], and how round they are.
fn corners(s: &Sides) -> (f32, u8) {
    let [tl, tr, br, bl] = s.radius;
    let bit = |r: f32, b: u8| if r > 0.0 { b } else { 0 };
    let round = tl.max(tr).max(br).max(bl);
    (round, bit(tl, 1) | bit(tr, 2) | bit(bl, 4) | bit(br, 8))
}

fn shape(p: &mut Painter, s: &Shape, r: Rect) {
    let (radius, bits) = corners(&s.sides);
    let s = &s.sides;
    if let Some(c) = s.background {
        p.corners(r, c, radius, bits);
    }
    let color = |i: usize| s.colors[i].unwrap_or(Color::BLACK);
    let same = (0..4).all(|i| s.has_border(i) && s.border[i] == s.border[0] && color(i) == color(0));
    if same {
        return p.outline_corners(r, color(0), radius, bits, s.border[0]);
    }
    let [t, right, b, l] = s.border;
    let strips = [
        Rect::new(r.x, r.y, r.w, t),
        Rect::new(r.right() - right, r.y, right, r.h),
        Rect::new(r.x, r.bottom() - b, r.w, b),
        Rect::new(r.x, r.y, l, r.h),
    ];
    // Those at the sides first, as the others are usually longer.
    for i in [1, 3, 0, 2] {
        if !s.has_border(i) {
            continue;
        }
        match bits {
            0 => p.rect(strips[i], color(i)),
            _ => p.clipped(strips[i], |p| p.outline_corners(r, color(i), radius, bits, s.border[i])),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_base64() {
        assert_eq!(super::base64("aGVsbG8="), b"hello");
    }
}
