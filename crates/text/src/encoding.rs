//! Decoding files into UTF-8 buffers and back.

/// Encodings Remex can load and save. Names match Sublime's `encoding` values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16LeBom,
    Utf16Be,
    Utf16BeBom,
    Windows1252,
    Latin1,
}

/// 0x80..=0x9F of Windows-1252; the rest equals Latin-1.
const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}',
    '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
];

impl Encoding {
    pub const ALL: [Encoding; 8] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Utf16Le,
        Encoding::Utf16LeBom,
        Encoding::Utf16Be,
        Encoding::Utf16BeBom,
        Encoding::Windows1252,
        Encoding::Latin1,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16LeBom => "UTF-16 LE with BOM",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Utf16BeBom => "UTF-16 BE with BOM",
            Encoding::Windows1252 => "Western (Windows 1252)",
            Encoding::Latin1 => "Western (ISO 8859-1)",
        }
    }

    pub fn from_name(name: &str) -> Option<Encoding> {
        Self::ALL.into_iter().find(|e| e.name().eq_ignore_ascii_case(name))
    }

    /// Picks the encoding from a BOM, then UTF-8 validity, then `fallback`.
    pub fn detect(bytes: &[u8], fallback: Encoding) -> Encoding {
        match bytes {
            [0xEF, 0xBB, 0xBF, ..] => Encoding::Utf8Bom,
            [0xFF, 0xFE, ..] => Encoding::Utf16LeBom,
            [0xFE, 0xFF, ..] => Encoding::Utf16BeBom,
            _ if std::str::from_utf8(bytes).is_ok() => Encoding::Utf8,
            _ => fallback,
        }
    }

    /// Decodes a whole file. UTF-8 input is passed through without a copy.
    pub fn decode(self, mut bytes: Vec<u8>) -> Vec<u8> {
        let utf16 = |skip: usize, conv: fn([u8; 2]) -> u16| {
            let units = bytes[skip.min(bytes.len())..].as_chunks::<2>().0.iter().map(|c| conv([c[0], c[1]]));
            char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect::<String>().into_bytes()
        };
        match self {
            Encoding::Utf8 => match String::from_utf8(bytes) {
                Ok(s) => s.into_bytes(),
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned().into_bytes(),
            },
            Encoding::Utf8Bom => {
                if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                    bytes.drain(..3);
                }
                Encoding::Utf8.decode(bytes)
            }
            Encoding::Utf16Le => utf16(0, u16::from_le_bytes),
            Encoding::Utf16LeBom => utf16(2, u16::from_le_bytes),
            Encoding::Utf16Be => utf16(0, u16::from_be_bytes),
            Encoding::Utf16BeBom => utf16(2, u16::from_be_bytes),
            Encoding::Latin1 => bytes.iter().map(|&b| b as char).collect::<String>().into_bytes(),
            Encoding::Windows1252 => bytes
                .iter()
                .map(|&b| if (0x80..0xA0).contains(&b) { CP1252[b as usize - 0x80] } else { b as char })
                .collect::<String>()
                .into_bytes(),
        }
    }

    pub fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8Bom => &[0xEF, 0xBB, 0xBF],
            Encoding::Utf16LeBom => &[0xFF, 0xFE],
            Encoding::Utf16BeBom => &[0xFE, 0xFF],
            _ => &[],
        }
    }

    /// Encodes text without a BOM. Returns `None` when a character does not
    /// exist in the target encoding, so that saving never loses data.
    pub fn encode(self, text: &str) -> Option<Vec<u8>> {
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => Some(text.as_bytes().to_vec()),
            Encoding::Utf16Le | Encoding::Utf16LeBom => {
                Some(text.encode_utf16().flat_map(u16::to_le_bytes).collect())
            }
            Encoding::Utf16Be | Encoding::Utf16BeBom => {
                Some(text.encode_utf16().flat_map(u16::to_be_bytes).collect())
            }
            Encoding::Latin1 => text.chars().map(|c| u8::try_from(c as u32).ok()).collect(),
            Encoding::Windows1252 => text
                .chars()
                .map(|c| match c as u32 {
                    0..=0x7F | 0xA0..=0xFF => Some(c as u8),
                    _ => CP1252.iter().position(|&x| x == c).map(|i| 0x80 + i as u8),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineEnding {
    #[default]
    Unix,
    Windows,
    Cr,
}

impl LineEnding {
    pub fn name(self) -> &'static str {
        match self {
            LineEnding::Unix => "Unix",
            LineEnding::Windows => "Windows",
            LineEnding::Cr => "CR",
        }
    }

    pub fn from_name(name: &str) -> Option<LineEnding> {
        Some(match name.to_ascii_lowercase().as_str() {
            "unix" | "lf" => LineEnding::Unix,
            "windows" | "crlf" => LineEnding::Windows,
            "cr" => LineEnding::Cr,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Unix => "\n",
            LineEnding::Windows => "\r\n",
            LineEnding::Cr => "\r",
        }
    }

    /// Looks at the first line break only, like Sublime does.
    pub fn detect(bytes: &[u8]) -> Option<LineEnding> {
        let i = memchr::memchr2(b'\n', b'\r', bytes)?;
        Some(match (bytes[i], bytes.get(i + 1)) {
            (b'\n', _) => LineEnding::Unix,
            (_, Some(b'\n')) => LineEnding::Windows,
            _ => LineEnding::Cr,
        })
    }
}

/// Converts `\r\n` and lone `\r` to `\n` in place.
pub fn normalize_newlines(mut text: Vec<u8>) -> Vec<u8> {
    let Some(first) = memchr::memchr(b'\r', &text) else { return text };
    let mut to = first;
    let mut from = first;
    while from < text.len() {
        let b = text[from];
        from += 1;
        text[to] = if b == b'\r' {
            if text.get(from) == Some(&b'\n') {
                from += 1;
            }
            b'\n'
        } else {
            b
        };
        to += 1;
    }
    text.truncate(to);
    text
}
