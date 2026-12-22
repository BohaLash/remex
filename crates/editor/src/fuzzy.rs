//! Fuzzy matching for lists: all characters in order, best places first.

#[derive(Clone, Debug, PartialEq)]
pub struct FuzzyMatch {
    pub score: i32,
    /// Byte offsets of the matched characters.
    pub at: Vec<usize>,
}

const GAP: i32 = -1;

/// A query that is matched against many texts.
pub struct Fuzzy {
    words: Vec<Vec<char>>,
    /// Bitmap of the letters needed, to reject most texts quickly.
    mask: u64,
}

fn bit(c: char) -> u64 {
    let c = c.to_ascii_lowercase();
    if c.is_ascii_alphanumeric() { 1 << (c as u32 % 59) } else { 0 }
}

impl Fuzzy {
    pub fn new(query: &str) -> Fuzzy {
        let words: Vec<Vec<char>> =
            query.split_whitespace().map(|w| w.chars().flat_map(char::to_lowercase).collect()).collect();
        Fuzzy { mask: words.iter().flatten().fold(0, |m, c| m | bit(*c)), words }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn find(&self, text: &str) -> Option<FuzzyMatch> {
        if self.words.is_empty() {
            return Some(FuzzyMatch { score: 0, at: vec![] });
        }
        let have = text.bytes().fold(0, |m, b| m | bit(b as char));
        if have & self.mask != self.mask {
            return None;
        }
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut total = FuzzyMatch { score: 0, at: vec![] };
        for word in &self.words {
            let m = best(word, &chars)?;
            total.score += m.score;
            total.at.extend(m.at);
        }
        total.at.sort_unstable();
        total.at.dedup();
        // Among equal matches the shorter text is more likely meant.
        total.score -= chars.len() as i32 / 8;
        Some(total)
    }
}

/// How good a place for a match a character is.
fn place(chars: &[(usize, char)], i: usize, last_part: usize) -> i32 {
    let c = chars[i].1;
    let before = i.checked_sub(1).map(|i| chars[i].1);
    let start = match before {
        None => 12,
        Some('/' | '\\') => 12,
        Some(b) if !b.is_alphanumeric() => 9,
        Some(b) if b.is_lowercase() && c.is_uppercase() => 8,
        Some(b) if !b.is_numeric() && c.is_numeric() => 4,
        _ => 0,
    };
    // File names count more than the folders they are in.
    start + if i >= last_part { 3 } else { 0 }
}

/// Finds the best alignment by dynamic programming over a bounded length.
fn best(word: &[char], chars: &[(usize, char)]) -> Option<FuzzyMatch> {
    const MAX: usize = 256;
    let skip = chars.len().saturating_sub(MAX);
    let chars = if skip > 0 && first_match(word, &chars[skip..]) {
        &chars[skip..]
    } else {
        &chars[..chars.len().min(MAX)]
    };
    if !first_match(word, chars) {
        return None;
    }
    let last_part = chars.iter().rposition(|c| c.1 == '/').map_or(0, |i| i + 1);
    let n = chars.len();
    const NONE: i32 = i32::MIN / 2;
    // `ends[k][i]`: best score with character `k` of the word placed at `i`.
    let mut ends = vec![NONE; n * word.len()];
    for (k, w) in word.iter().enumerate() {
        let mut reach = NONE;
        for i in k..n {
            if k > 0 && i > 0 {
                reach = (reach + GAP).max(ends[(k - 1) * n + i - 1] + GAP);
            }
            if chars[i].1.to_lowercase().next() != Some(*w) {
                continue;
            }
            let here = place(chars, i, last_part) + 4;
            let from = match k {
                0 => -(i.min(10) as i32),
                _ => reach.max(ends[(k - 1) * n + i - 1] + 7),
            };
            if from > NONE / 2 {
                ends[k * n + i] = here + from;
            }
        }
    }
    let last = &ends[(word.len() - 1) * n..];
    let mut i = (0..n).max_by_key(|&i| (last[i], std::cmp::Reverse(i)))?;
    let score = last[i];
    let mut at = vec![chars[i].0];
    for k in (1..word.len()).rev() {
        let row = &ends[(k - 1) * n..k * n];
        let want = ends[k * n + i] - place(chars, i, last_part) - 4;
        let next = if row[i - 1] + 7 == want {
            i - 1
        } else {
            (0..i).rev().find(|&j| row[j] > NONE / 2 && row[j] + GAP * (i - j) as i32 == want)?
        };
        i = next;
        at.push(chars[i].0);
    }
    at.reverse();
    Some(FuzzyMatch { score, at })
}

fn first_match(word: &[char], chars: &[(usize, char)]) -> bool {
    let mut it = chars.iter();
    word.iter().all(|w| it.any(|c| c.1.to_lowercase().next() == Some(*w)))
}
