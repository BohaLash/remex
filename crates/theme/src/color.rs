//! Colors and the CSS-like expressions that describe them.

use std::collections::HashMap;

/// Variables an expression may refer to, unresolved.
pub type Vars = HashMap<String, String>;

/// sRGB with straight alpha, all components from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Color = Color::new(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Color = Color::new(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Color = Color::new(1.0, 1.0, 1.0, 1.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }

    pub fn from_rgba8(c: [u8; 4]) -> Color {
        let [r, g, b, a] = c.map(|v| f32::from(v) / 255.0);
        Color { r, g, b, a }
    }

    pub fn to_rgba8(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    pub fn to_hex(self) -> String {
        let [r, g, b, a] = self.to_rgba8();
        if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
    }

    pub fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }

    pub fn fade(self, by: f32) -> Color {
        Color { a: self.a * by, ..self }
    }

    /// `share` of this color and the rest of `other`.
    pub fn mix(self, other: Color, share: f32) -> Color {
        let m = |a: f32, b: f32| a * share + b * (1.0 - share);
        Color::new(m(self.r, other.r), m(self.g, other.g), m(self.b, other.b), m(self.a, other.a))
    }

    /// This color drawn on top of `below`.
    pub fn over(self, below: Color) -> Color {
        let a = self.a + below.a * (1.0 - self.a);
        if a <= 0.0 {
            return Color::TRANSPARENT;
        }
        let m = |t: f32, b: f32| (t * self.a + b * below.a * (1.0 - self.a)) / a;
        Color::new(m(self.r, below.r), m(self.g, below.g), m(self.b, below.b), a)
    }

    pub fn luminance(self) -> f32 {
        let l = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * l(self.r) + 0.7152 * l(self.g) + 0.0722 * l(self.b)
    }

    pub fn contrast(self, other: Color) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Perceived brightness, used to tell light from dark backgrounds.
    pub fn brightness(self) -> f32 {
        0.299 * self.r + 0.587 * self.g + 0.114 * self.b
    }

    /// Hue in degrees, saturation and lightness from 0 to 1.
    pub fn to_hsl(self) -> [f32; 3] {
        let max = self.r.max(self.g).max(self.b);
        let min = self.r.min(self.g).min(self.b);
        let (l, d) = ((max + min) / 2.0, max - min);
        if d < 1e-6 {
            return [0.0, 0.0, l];
        }
        let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
        let h = if max == self.r {
            (self.g - self.b) / d + if self.g < self.b { 6.0 } else { 0.0 }
        } else if max == self.g {
            (self.b - self.r) / d + 2.0
        } else {
            (self.r - self.g) / d + 4.0
        };
        [h * 60.0, s, l]
    }

    pub fn from_hsl([h, s, l]: [f32; 3], a: f32) -> Color {
        let (h, s, l) = (h.rem_euclid(360.0) / 30.0, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
        let f = |n: f32| {
            let k = (n + h) % 12.0;
            l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
        };
        Color::new(f(0.0), f(8.0), f(4.0), a)
    }

    fn from_hwb(h: f32, w: f32, b: f32, a: f32) -> Color {
        if w + b >= 1.0 {
            let g = w / (w + b);
            return Color::new(g, g, g, a);
        }
        let c = Color::from_hsl([h, 1.0, 0.5], a);
        let m = |v: f32| v * (1.0 - w - b) + w;
        Color::new(m(c.r), m(c.g), m(c.b), a)
    }

    /// Moves towards black or white until the contrast to `bg` is `ratio`.
    pub fn min_contrast(self, bg: Color, ratio: f32) -> Color {
        if self.contrast(bg) >= ratio {
            return self;
        }
        let target = if bg.luminance() > 0.18 { Color::BLACK } else { Color::WHITE };
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..12 {
            let mid = (lo + hi) / 2.0;
            if self.mix(target, 1.0 - mid).contrast(bg) >= ratio { hi = mid } else { lo = mid }
        }
        self.mix(target, 1.0 - hi).with_alpha(self.a)
    }

    pub fn parse(text: &str) -> Option<Color> {
        Color::eval(text, &Vars::new())
    }

    /// Evaluates a color expression.
    pub fn eval(text: &str, vars: &Vars) -> Option<Color> {
        eval(text, vars, 0)
    }

    /// Applies adjusters such as `l(- 30%) a(0.5)`.
    pub fn adjust(self, adjusters: &str, vars: &Vars) -> Color {
        split(adjusters).into_iter().fold(self, |c, f| adjuster(c, f, vars, 0).unwrap_or(c))
    }
}

fn eval(text: &str, vars: &Vars, depth: usize) -> Option<Color> {
    let text = text.trim();
    if depth > 32 {
        return None;
    }
    if let Some(hex) = text.strip_prefix('#') {
        return parse_hex(hex);
    }
    let Some((name, args)) = call(text) else { return named(text) };
    match name {
        "var" => eval(vars.get(args.trim())?, vars, depth + 1),
        "rgb" | "rgba" => {
            let v = numbers(args)?;
            let channel = |(n, pct): (f32, bool)| if pct { n } else { n / 255.0 };
            Some(Color::new(channel(*v.first()?), channel(*v.get(1)?), channel(*v.get(2)?), alpha(&v)))
        }
        "hsl" | "hsla" => {
            let v = numbers(args)?;
            Some(Color::from_hsl([v.first()?.0, v.get(1)?.0, v.get(2)?.0], alpha(&v)))
        }
        "hwb" => {
            let v = numbers(args)?;
            Some(Color::from_hwb(v.first()?.0, v.get(1)?.0, v.get(2)?.0, alpha(&v)))
        }
        "color" => {
            let parts = split(args);
            let base = eval(parts.first()?, vars, depth + 1)?;
            parts[1..].iter().try_fold(base, |c, f| adjuster(c, f, vars, depth + 1))
        }
        _ => None,
    }
}

fn alpha(v: &[(f32, bool)]) -> f32 {
    v.get(3).map_or(1.0, |a| a.0)
}

/// `name(args)` as its two parts.
fn call(text: &str) -> Option<(&str, &str)> {
    let open = text.find('(')?;
    Some((text[..open].trim(), text[open + 1..].strip_suffix(')')?))
}

/// Splits at spaces outside of parentheses.
fn split(text: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0, None);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if c.is_whitespace() && depth == 0 {
            // `l (…)` is one function.
            if let Some(s) = start
                && !text[i..].trim_start().starts_with('(')
            {
                out.push(&text[s..i]);
                start = None;
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    out.extend(start.map(|s| text[s..].trim_end()));
    out
}

/// Percentages are divided by 100 and flagged.
fn number(text: &str) -> Option<(f32, bool)> {
    let text = text.trim();
    if let Some(p) = text.strip_suffix('%') {
        return Some((p.trim().parse::<f32>().ok()? / 100.0, true));
    }
    Some((text.trim_end_matches("deg").parse().ok()?, false))
}

fn numbers(args: &str) -> Option<Vec<(f32, bool)>> {
    args.split([',', '/', ' ']).filter(|s| !s.trim().is_empty()).map(number).collect()
}

fn adjuster(c: Color, text: &str, vars: &Vars, depth: usize) -> Option<Color> {
    let (name, args) = call(text)?;
    let relative = |old: f32| {
        let args = args.trim();
        let op = args.chars().next()?;
        Some(match op {
            '+' => old + number(&args[1..])?.0,
            '-' => old - number(&args[1..])?.0,
            '*' => old * number(&args[1..])?.0,
            _ => number(args)?.0,
        })
    };
    let [h, s, l] = c.to_hsl();
    Some(match name {
        "a" | "alpha" => c.with_alpha(relative(c.a)?.clamp(0.0, 1.0)),
        "h" | "hue" => Color::from_hsl([relative(h)?, s, l], c.a),
        "s" | "saturation" => Color::from_hsl([h, relative(s)?, l], c.a),
        "l" | "lightness" => Color::from_hsl([h, s, relative(l)?], c.a),
        "blend" | "blenda" => {
            let parts = split(args);
            let other = eval(parts.first()?, vars, depth + 1)?;
            let share = number(parts.get(1)?)?.0;
            let mixed = match parts.get(2) {
                Some(&"hsl") => {
                    let [h2, s2, l2] = other.to_hsl();
                    let turn = (h2 - h + 540.0).rem_euclid(360.0) - 180.0;
                    let m = |a: f32, b: f32| a * share + b * (1.0 - share);
                    Color::from_hsl([h + turn * (1.0 - share), m(s, s2), m(l, l2)], m(c.a, other.a))
                }
                _ => c.mix(other, share),
            };
            if name == "blend" { mixed.with_alpha(c.a) } else { mixed }
        }
        "min-contrast" => {
            let parts = split(args);
            c.min_contrast(eval(parts.first()?, vars, depth + 1)?, number(parts.get(1)?)?.0)
        }
        _ => return None,
    })
}

fn parse_hex(hex: &str) -> Option<Color> {
    let v = u32::from_str_radix(hex, 16).ok()?;
    let n = |shift: u32| ((v >> shift) & 15) as u8 * 17;
    Some(Color::from_rgba8(match hex.len() {
        3 => [n(8), n(4), n(0), 255],
        4 => [n(12), n(8), n(4), n(0)],
        6 => [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255],
        8 => v.to_be_bytes(),
        _ => return None,
    }))
}

fn named(name: &str) -> Option<Color> {
    let name = name.to_ascii_lowercase();
    if name == "transparent" {
        return Some(Color::TRANSPARENT);
    }
    let i = NAMES.binary_search_by(|(n, _)| (*n).cmp(&name)).ok()?;
    let [_, r, g, b] = NAMES[i].1.to_be_bytes();
    Some(Color::from_rgba8([r, g, b, 255]))
}

#[rustfmt::skip]
static NAMES: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700),
    ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb),
    ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd),
    ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];
