//! Character classes: an ASCII bitmap plus range and property items.

/// A set of byte values.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct ByteSet([u64; 4]);

impl ByteSet {
    pub const ALL: ByteSet = ByteSet([u64::MAX; 4]);

    #[inline]
    pub fn contains(&self, b: u8) -> bool {
        self.0[(b >> 6) as usize] & (1 << (b & 63)) != 0
    }

    pub fn insert(&mut self, b: u8) {
        self.0[(b >> 6) as usize] |= 1 << (b & 63);
    }

    pub fn remove(&mut self, b: u8) {
        self.0[(b >> 6) as usize] &= !(1 << (b & 63));
    }

    pub fn union(&mut self, o: &ByteSet) {
        for i in 0..4 {
            self.0[i] |= o.0[i];
        }
    }

    pub fn intersect(&mut self, o: &ByteSet) {
        for i in 0..4 {
            self.0[i] &= o.0[i];
        }
    }

    /// The set with only the last five bits of every byte.
    pub fn fold(&self) -> u32 {
        self.0.iter().fold(0, |all, w| all | *w as u32 | (*w >> 32) as u32)
    }

    /// Only ASCII, or only the other bytes.
    pub fn half(&self, ascii: bool) -> ByteSet {
        let w = self.0;
        ByteSet(if ascii { [w[0], w[1], 0, 0] } else { [0, 0, w[2], w[3]] })
    }

    pub fn len(&self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0 == [0; 4]
    }

    /// Every byte that can begin a non-ASCII character. Stray continuation
    /// bytes are included because buffers may hold invalid UTF-8.
    pub fn insert_non_ascii(&mut self) {
        self.0[2] = u64::MAX;
        self.0[3] = u64::MAX;
    }
}

impl std::fmt::Debug for ByteSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ByteSet({})", self.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    Any,
    Alpha,
    Digit,
    Alnum,
    Upper,
    Lower,
    Space,
    Punct,
    Symbol,
    Cntrl,
    Graph,
    Print,
    XDigit,
    Word,
    Blank,
    Ascii,
    Letter,
    Number,
    Mark,
    Han,
    Hiragana,
    Katakana,
    Greek,
    Cyrillic,
    Latin,
    Hebrew,
    Arabic,
    Format,
    LetterNumber,
    OtherNumber,
    TitleLetter,
    ModifierLetter,
    OtherLetter,
    Connector,
    Dash,
    Open,
    Close,
    Initial,
    Final,
    OtherPunct,
    MathSymbol,
    Currency,
    ModifierSymbol,
    OtherSymbol,
}

impl Prop {
    pub fn from_name(name: &str) -> Option<Prop> {
        let key: String =
            name.chars().filter(|c| !matches!(c, '_' | ' ' | '-')).collect::<String>().to_ascii_lowercase();
        Some(match key.as_str() {
            "any" => Prop::Any,
            "alpha" | "alphabetic" => Prop::Alpha,
            "digit" | "nd" | "decimalnumber" => Prop::Digit,
            "alnum" => Prop::Alnum,
            "upper" | "lu" | "uppercase" | "uppercaseletter" => Prop::Upper,
            "lower" | "ll" | "lowercase" | "lowercaseletter" => Prop::Lower,
            "space" | "whitespace" | "z" | "zs" | "separator" => Prop::Space,
            "punct" | "p" | "punctuation" => Prop::Punct,
            "pc" | "connectorpunctuation" => Prop::Connector,
            "pd" | "dashpunctuation" => Prop::Dash,
            "ps" | "openpunctuation" => Prop::Open,
            "pe" | "closepunctuation" => Prop::Close,
            "pi" | "initialpunctuation" => Prop::Initial,
            "pf" | "finalpunctuation" => Prop::Final,
            "po" | "otherpunctuation" => Prop::OtherPunct,
            "s" | "symbol" => Prop::Symbol,
            "sm" | "mathsymbol" => Prop::MathSymbol,
            "sc" | "currencysymbol" => Prop::Currency,
            "sk" | "modifiersymbol" => Prop::ModifierSymbol,
            "so" | "othersymbol" | "emoji" => Prop::OtherSymbol,
            "cntrl" | "cc" | "c" | "control" => Prop::Cntrl,
            "cf" | "format" => Prop::Format,
            "graph" => Prop::Graph,
            "print" => Prop::Print,
            "xdigit" => Prop::XDigit,
            "word" | "xidcontinue" | "idcontinue" | "idc" | "w" => Prop::Word,
            "blank" => Prop::Blank,
            "ascii" => Prop::Ascii,
            "l" | "letter" | "xidstart" | "idstart" | "ids" => Prop::Letter,
            "lt" | "titlecaseletter" => Prop::TitleLetter,
            "lm" | "modifierletter" => Prop::ModifierLetter,
            "lo" | "otherletter" => Prop::OtherLetter,
            "nl" | "letternumber" => Prop::LetterNumber,
            "no" | "othernumber" => Prop::OtherNumber,
            "n" | "number" => Prop::Number,
            "m" | "mark" | "mn" | "mc" | "me" => Prop::Mark,
            "han" => Prop::Han,
            "hiragana" => Prop::Hiragana,
            "katakana" | "kana" => Prop::Katakana,
            "greek" => Prop::Greek,
            "cyrillic" => Prop::Cyrillic,
            "latin" => Prop::Latin,
            "hebrew" => Prop::Hebrew,
            "arabic" => Prop::Arabic,
            _ => return None,
        })
    }

    fn matches(self, c: char) -> bool {
        let u = c as u32;
        match self {
            Prop::Any => true,
            Prop::Alpha | Prop::Letter => c.is_alphabetic(),
            Prop::Digit => c.is_ascii_digit() || (u >= 0x80 && c.is_numeric() && decimal_digit(u)),
            Prop::Number => c.is_numeric(),
            Prop::Format => matches!(u, 0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x8E2 | 0x180E
                | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
                | 0xFFF9..=0xFFFB | 0x110BD | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F),
            Prop::Alnum => c.is_alphanumeric(),
            Prop::Upper => c.is_uppercase(),
            Prop::Lower => c.is_lowercase(),
            Prop::Space => c.is_whitespace(),
            Prop::Punct => {
                if c.is_ascii() {
                    c.is_ascii_punctuation()
                } else {
                    matches!(u, 0xA1 | 0xA7 | 0xAB | 0xB6 | 0xB7 | 0xBB | 0xBF | 0x2010..=0x2027
                        | 0x2030..=0x205E | 0x3001..=0x3003 | 0x3008..=0x3011 | 0x3014..=0x301F
                        | 0xFF01..=0xFF0F | 0xFF1A..=0xFF20)
                }
            }
            Prop::Symbol => {
                matches!(c, '$' | '+' | '<' | '=' | '>' | '^' | '`' | '|' | '~')
                    || matches!(u, 0xA2..=0xA9 | 0xAC | 0xAE..=0xB1 | 0xB4 | 0xB8 | 0xD7 | 0xF7
                        | 0x20A0..=0x20C0 | 0x2100..=0x214F | 0x2190..=0x2BFF | 0x1F000..=0x1FAFF)
                        && !c.is_alphanumeric()
            }
            Prop::Cntrl => c.is_control(),
            Prop::Graph => !c.is_whitespace() && !c.is_control(),
            Prop::Print => !c.is_control(),
            Prop::XDigit => c.is_ascii_hexdigit(),
            Prop::Word => is_word(c),
            Prop::Blank => {
                c == ' '
                    || c == '\t'
                    || (u >= 0x80 && c.is_whitespace() && u != 0x85 && u != 0x2028 && u != 0x2029)
            }
            Prop::Ascii => c.is_ascii(),
            Prop::Mark => is_mark(u),
            Prop::Han => matches!(u, 0x2E80..=0x2FD5 | 0x3005 | 0x3007 | 0x3021..=0x3029 | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF),
            Prop::Hiragana => matches!(u, 0x3041..=0x309F),
            Prop::Katakana => matches!(u, 0x30A0..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9D),
            Prop::Greek => matches!(u, 0x370..=0x3FF | 0x1F00..=0x1FFF),
            Prop::Cyrillic => {
                matches!(u, 0x400..=0x52F | 0x1C80..=0x1C88 | 0x2DE0..=0x2DFF | 0xA640..=0xA69F)
            }
            Prop::Latin => {
                c.is_alphabetic()
                    && matches!(u, 0x41..=0x24F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xFF21..=0xFF5A)
            }
            Prop::Hebrew => matches!(u, 0x591..=0x5F4),
            Prop::Arabic => matches!(u, 0x600..=0x6FF | 0x750..=0x77F | 0x8A0..=0x8FF),
            Prop::LetterNumber => letter_number(u),
            Prop::OtherNumber => c.is_numeric() && !letter_number(u) && !Prop::Digit.matches(c),
            Prop::TitleLetter => {
                matches!(u, 0x1C5 | 0x1C8 | 0x1CB | 0x1F2 | 0x1F88..=0x1F8F | 0x1F98..=0x1F9F
                | 0x1FA8..=0x1FAF | 0x1FBC | 0x1FCC | 0x1FFC)
            }
            Prop::ModifierLetter => {
                c.is_alphabetic()
                    && matches!(u, 0x2B0..=0x2EE | 0x374 | 0x37A | 0x559 | 0x640
                | 0x6E5 | 0x6E6 | 0x1D2C..=0x1D6A | 0x1D9B..=0x1DBF | 0x2071 | 0x207F | 0x2090..=0x209C
                | 0x3005 | 0x3031..=0x3035 | 0x303B | 0x309D | 0x309E | 0x30FC..=0x30FE)
            }
            Prop::OtherLetter => {
                c.is_alphabetic()
                    && !c.is_uppercase()
                    && !c.is_lowercase()
                    && !letter_number(u)
                    && !Prop::TitleLetter.matches(c)
                    && !Prop::ModifierLetter.matches(c)
            }
            Prop::Connector => {
                matches!(u, 0x5F | 0x203F | 0x2040 | 0x2054 | 0xFE33 | 0xFE34 | 0xFE4D..=0xFE4F | 0xFF3F)
            }
            Prop::Dash => matches!(
                u,
                0x2D | 0x58A | 0x5BE | 0x2010
                    ..=0x2015 | 0x2E3A | 0x2E3B | 0x301C | 0x3030 | 0xFE58 | 0xFE63 | 0xFF0D
            ),
            Prop::Open => matches!(
                c,
                '(' | '[' | '{' | '‚' | '„' | '⟨' | '〈' | '《' | '「' | '『' | '【' | '（' | '［' | '｛'
            ),
            Prop::Close => {
                matches!(c, ')' | ']' | '}' | '⟩' | '〉' | '》' | '」' | '』' | '】' | '）' | '］' | '｝')
            }
            Prop::Initial => matches!(c, '«' | '‘' | '‛' | '“' | '‟' | '‹'),
            Prop::Final => matches!(c, '»' | '’' | '”' | '›'),
            Prop::OtherPunct => {
                Prop::Punct.matches(c)
                    && !Prop::Symbol.matches(c)
                    && ![Prop::Connector, Prop::Dash, Prop::Open, Prop::Close, Prop::Initial, Prop::Final]
                        .iter()
                        .any(|p| p.matches(c))
            }
            Prop::MathSymbol => {
                matches!(c, '+' | '<' | '=' | '>' | '|' | '~' | '¬' | '±' | '×' | '÷')
                    || matches!(u, 0x2044 | 0x2190..=0x2194 | 0x2200..=0x22FF | 0x27C0..=0x27E5 | 0x2900..=0x2982
                    | 0x2999..=0x29D7 | 0x29DC..=0x2AFF)
            }
            Prop::Currency => matches!(u, 0x24 | 0xA2..=0xA5 | 0x20A0..=0x20C0 | 0xFF04),
            Prop::ModifierSymbol => matches!(c, '^' | '`' | '¨' | '¯' | '´' | '¸'),
            Prop::OtherSymbol => {
                Prop::Symbol.matches(c)
                    && ![Prop::MathSymbol, Prop::Currency, Prop::ModifierSymbol].iter().any(|p| p.matches(c))
            }
        }
    }
}

fn decimal_digit(u: u32) -> bool {
    matches!(u, 0x660..=0x669 | 0x6F0..=0x6F9 | 0x966..=0x96F | 0x9E6..=0x9EF | 0xE50..=0xE59 | 0xFF10..=0xFF19)
}

fn letter_number(u: u32) -> bool {
    matches!(u, 0x16EE..=0x16F0 | 0x2160..=0x2188 | 0x3007 | 0x3021..=0x3029 | 0x3038..=0x303A)
}

fn is_mark(u: u32) -> bool {
    matches!(u, 0x300..=0x36F | 0x483..=0x489 | 0x591..=0x5BD | 0x610..=0x61A | 0x64B..=0x65F
        | 0x900..=0x903 | 0x93A..=0x94F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF
        | 0x3099..=0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xE0100..=0xE01EF)
}

pub fn is_word(c: char) -> bool {
    if c.is_ascii() {
        return c == '_' || c.is_ascii_alphanumeric();
    }
    c.is_alphanumeric() || (c as u32 >= 0x300 && is_mark(c as u32))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Range(char, char),
    Prop(Prop, bool),
    Nested(Class),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Class {
    items: Vec<Item>,
    /// Further sets that must match too (`&&`).
    and: Vec<Class>,
    negated: bool,
    ignore_case: bool,
    /// Precomputed answers for ASCII.
    ascii: [u64; 2],
}

impl Class {
    pub fn new(items: Vec<Item>, and: Vec<Class>, negated: bool, ignore_case: bool) -> Class {
        let mut c = Class { items, and, negated, ignore_case, ascii: [0; 2] };
        for b in 0..128u8 {
            if c.slow(b as char) {
                c.ascii[(b >> 6) as usize] |= 1 << (b & 63);
            }
        }
        c
    }

    pub fn prop(p: Prop, negated: bool) -> Class {
        Class::new(vec![Item::Prop(p, false)], vec![], negated, false)
    }

    fn has(&self, c: char) -> bool {
        self.items.iter().any(|i| match i {
            Item::Range(a, b) => (*a..=*b).contains(&c),
            Item::Prop(p, neg) => p.matches(c) != *neg,
            Item::Nested(n) => n.contains(c),
        }) && self.and.iter().all(|a| a.contains(c))
    }

    fn slow(&self, c: char) -> bool {
        let mut hit = self.has(c);
        if !hit && self.ignore_case {
            hit = fold_variants(c).any(|v| self.has(v));
        }
        hit != self.negated
    }

    #[inline]
    pub fn contains(&self, c: char) -> bool {
        let u = c as u32;
        if u < 128 { self.ascii[(u >> 6) as usize] & (1 << (u & 63)) != 0 } else { self.slow(c) }
    }

    #[inline]
    pub fn contains_ascii(&self, b: u8) -> bool {
        self.ascii[(b >> 6) as usize & 1] & (1 << (b & 63)) != 0
    }

    pub fn first_bytes(&self) -> ByteSet {
        let mut set = ByteSet([self.ascii[0], self.ascii[1], 0, 0]);
        let ascii_only = !self.negated
            && !self.ignore_case
            && self.items.iter().all(|i| match i {
                Item::Range(_, b) => b.is_ascii(),
                Item::Prop(p, neg) => !neg && matches!(p, Prop::XDigit | Prop::Ascii),
                Item::Nested(_) => false,
            });
        if !ascii_only {
            set.insert_non_ascii();
        }
        set
    }
}

/// Other characters equal to `c` under simple case folding.
pub fn fold_variants(c: char) -> impl Iterator<Item = char> {
    fn single(mut it: impl ExactSizeIterator<Item = char>) -> Option<char> {
        if it.len() == 1 { it.next() } else { None }
    }
    let (lower, upper) = if c.is_ascii() {
        (Some(c.to_ascii_lowercase()), Some(c.to_ascii_uppercase()))
    } else {
        (single(c.to_lowercase()), single(c.to_uppercase()))
    };
    [lower, upper].into_iter().flatten().filter(move |&v| v != c)
}

pub fn eq_fold(a: char, b: char) -> bool {
    a == b || fold_variants(a).any(|v| v == b)
}
