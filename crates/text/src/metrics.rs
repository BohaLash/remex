//! Additive text measurements kept for every subtree of the rope.

/// Sizes of a span of text. All fields simply add up when spans are joined,
/// even when a span boundary falls in the middle of a UTF-8 sequence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub bytes: usize,
    /// Unicode scalar values, counted as bytes that are not continuations.
    pub chars: usize,
    /// Number of `\n` bytes.
    pub newlines: usize,
    /// Bytes in leaves whose `chars` and `newlines` are still estimates.
    pub unindexed: usize,
}

impl Metrics {
    pub fn of(text: &[u8]) -> Self {
        Metrics { bytes: text.len(), chars: count_chars(text), newlines: count_newlines(text), unindexed: 0 }
    }

    /// Guess for a span that was not read yet.
    pub fn estimate(bytes: usize, avg_line: usize) -> Self {
        Metrics { bytes, chars: bytes, newlines: bytes / avg_line.max(1), unindexed: bytes }
    }

    /// Whether it is known that the text does not have this byte.
    pub fn lacks(&self, byte: u8) -> bool {
        byte == b'\n' && self.newlines == 0 && self.unindexed == 0
    }
}

impl std::ops::Add for Metrics {
    type Output = Metrics;
    fn add(self, o: Metrics) -> Metrics {
        Metrics {
            bytes: self.bytes + o.bytes,
            chars: self.chars + o.chars,
            newlines: self.newlines + o.newlines,
            unindexed: self.unindexed + o.unindexed,
        }
    }
}

/// What is left without a part. A file that vanished meanwhile may have less in it
/// than was counted before.
impl std::ops::Sub for Metrics {
    type Output = Metrics;
    fn sub(self, o: Metrics) -> Metrics {
        Metrics {
            bytes: self.bytes - o.bytes,
            chars: self.chars.saturating_sub(o.chars),
            newlines: self.newlines.saturating_sub(o.newlines),
            unindexed: self.unindexed.saturating_sub(o.unindexed),
        }
    }
}

#[inline]
pub fn is_char_start(b: u8) -> bool {
    (b as i8) >= -0x40
}

pub fn count_newlines(text: &[u8]) -> usize {
    memchr::memchr_iter(b'\n', text).count()
}

/// Counts characters in blocks small enough for a `u8` accumulator, which the
/// compiler turns into SIMD code.
pub fn count_chars(text: &[u8]) -> usize {
    text.chunks(255).map(|c| c.iter().fold(0u8, |n, &b| n + is_char_start(b) as u8) as usize).sum()
}

/// Byte offset of the `n`-th (0-based) character start, or `text.len()`.
pub fn nth_char(text: &[u8], mut n: usize) -> usize {
    let mut base = 0;
    for chunk in text.chunks(255) {
        let count = count_chars(chunk);
        if n < count {
            for (i, &b) in chunk.iter().enumerate() {
                if is_char_start(b) {
                    if n == 0 {
                        return base + i;
                    }
                    n -= 1;
                }
            }
        }
        n -= count;
        base += chunk.len();
    }
    text.len()
}
