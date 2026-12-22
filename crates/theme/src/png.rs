//! A small PNG decoder for theme textures.

/// Pixels as RGBA with straight alpha, 8 bits per channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

const MAX_SIDE: usize = 8192;
/// First column, first row and steps of the interlacing passes.
const PASSES: [[usize; 4]; 7] =
    [[0, 0, 8, 8], [4, 0, 8, 8], [0, 4, 4, 8], [2, 0, 4, 4], [0, 2, 2, 4], [1, 0, 2, 2], [0, 1, 1, 2]];

pub fn decode(data: &[u8]) -> Option<Image> {
    let mut rest = data.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (mut head, mut packed) = (None, Vec::new());
    let (mut palette, mut trns): (&[u8], &[u8]) = (&[], &[]);
    while rest.len() >= 12 {
        let len = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let body = rest.get(8..8usize.checked_add(len)?)?;
        match &rest[4..8] {
            b"IHDR" => head = Some(body),
            b"PLTE" => palette = body,
            b"tRNS" => trns = body,
            b"IDAT" => packed.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        rest = rest.get(len + 12..)?;
    }
    let head = head.filter(|h| h.len() >= 13)?;
    let side = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().unwrap()) as usize;
    let (width, height, depth, kind) = (side(0), side(4), head[8] as usize, head[9]);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    if !matches!(depth, 1 | 2 | 4 | 8 | 16) {
        return None;
    }
    let channels = match kind {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let bits = channels * depth;
    let passes: &[[usize; 4]] = if head[12] == 1 { &PASSES } else { &[[0, 0, 1, 1]] };
    let limit = (width * bits / 8 + 2) * height * 2 + 64;
    let mut raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&packed, limit).ok()?;

    let mut rgba = vec![0; width * height * 4];
    let mut at = 0;
    for &[x0, y0, dx, dy] in passes {
        let w = (width + dx - 1).saturating_sub(x0) / dx;
        let h = (height + dy - 1).saturating_sub(y0) / dy;
        if w == 0 || h == 0 {
            continue;
        }
        let row_len = (w * bits).div_ceil(8);
        let size = (row_len + 1) * h;
        let block = raw.get_mut(at..at + size)?;
        at += size;
        unfilter(block, row_len, bits.div_ceil(8))?;
        for (y, row) in block.chunks(row_len + 1).enumerate() {
            let row = &row[1..];
            let raw_sample = |i: usize| match depth {
                16 => u16::from_be_bytes([row[i * 2], row[i * 2 + 1]]),
                8 => u16::from(row[i]),
                _ => u16::from(row[i * depth / 8] >> (8 - depth - i * depth % 8)) & ((1 << depth) - 1),
            };
            let sample = |i: usize| match depth {
                16 => (raw_sample(i) >> 8) as u8,
                8 => raw_sample(i) as u8,
                _ => (raw_sample(i) * 255 / ((1 << depth) - 1)) as u8,
            };
            // Images without alpha may name one transparent color instead.
            let keyed = |i: usize, n: usize| {
                trns.len() >= n * 2
                    && (0..n).all(|c| raw_sample(i + c) == u16::from_be_bytes([trns[c * 2], trns[c * 2 + 1]]))
            };
            for x in 0..w {
                let i = x * channels;
                let px = match kind {
                    0 => [sample(i), sample(i), sample(i), if keyed(i, 1) { 0 } else { 255 }],
                    2 => [sample(i), sample(i + 1), sample(i + 2), if keyed(i, 3) { 0 } else { 255 }],
                    3 => {
                        let n = raw_sample(i) as usize;
                        let c = palette.get(n * 3..n * 3 + 3)?;
                        [c[0], c[1], c[2], trns.get(n).copied().unwrap_or(255)]
                    }
                    4 => [sample(i), sample(i), sample(i), sample(i + 1)],
                    _ => [sample(i), sample(i + 1), sample(i + 2), sample(i + 3)],
                };
                let out = ((y0 + y * dy) * width + x0 + x * dx) * 4;
                rgba[out..out + 4].copy_from_slice(&px);
            }
        }
    }
    Some(Image { width, height, rgba })
}

fn unfilter(block: &mut [u8], row_len: usize, bpp: usize) -> Option<()> {
    let stride = row_len + 1;
    for y in 0..block.len() / stride {
        let (before, rest) = block.split_at_mut(y * stride);
        let row = &mut rest[..stride];
        let up = |i: usize| if y > 0 { before[(y - 1) * stride + i] } else { 0 };
        let filter = row[0];
        for i in 1..stride {
            let left = if i > bpp { row[i - bpp] } else { 0 };
            let add = match filter {
                0 => 0,
                1 => left,
                2 => up(i),
                3 => ((u16::from(left) + u16::from(up(i))) / 2) as u8,
                4 => {
                    let (a, b) = (i16::from(left), i16::from(up(i)));
                    let c = if i > bpp { i16::from(up(i - bpp)) } else { 0 };
                    let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                    (if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }) as u8
                }
                _ => return None,
            };
            row[i] = row[i].wrapping_add(add);
        }
    }
    Some(())
}
