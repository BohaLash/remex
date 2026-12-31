//! Checks spelling with Hunspell and its dictionaries, if they are installed.

use crate::dl::library;
use remex_editor::spell::Checked;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::mpsc::{Sender, channel};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

library! {
    Hunspell = [c"libhunspell-1.7.so.0", c"libhunspell-1.8.so.0", c"libhunspell-1.6.so.0", c"libhunspell.so"];
    fn Hunspell_create(rules: *const c_char, words: *const c_char) -> *mut c_void;
    fn Hunspell_get_dic_encoding(h: *mut c_void) -> *const c_char;
    fn Hunspell_spell(h: *mut c_void, word: *const c_char) -> c_int;
    fn Hunspell_suggest(h: *mut c_void, list: *mut *mut *mut c_char, word: *const c_char) -> c_int;
    fn Hunspell_free_list(h: *mut c_void, list: *mut *mut *mut c_char, n: c_int);
}

enum Order {
    Check(Vec<String>, Option<String>, Checked),
    Suggest(String, Option<String>, Sender<Vec<String>>),
}

/// The dictionaries that are installed, by language.
fn dictionaries() -> BTreeMap<String, PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or(home.map(|h| h.join(".local/share")));
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share".into());
    let mut folders: Vec<PathBuf> = data.into_iter().collect();
    folders.extend(system.split(':').map(PathBuf::from));
    folders.push("/usr/share".into());
    let mut out = BTreeMap::new();
    for f in folders.iter().flat_map(|f| [f.join("hunspell"), f.join("myspell/dicts"), f.join("myspell")]) {
        for e in std::fs::read_dir(f).into_iter().flatten().flatten() {
            let path = e.path();
            let is_words =
                path.extension().is_some_and(|x| x == "dic") && path.with_extension("aff").exists();
            if let Some(name) = path.file_stem().filter(|_| is_words) {
                let name = name.to_string_lossy().into_owned();
                // Rules for hyphens are no dictionaries.
                if !name.starts_with("hyph") {
                    out.entry(name).or_insert(path);
                }
            }
        }
    }
    out
}

/// The language of the user, or else one that is there.
fn usual(all: &BTreeMap<String, PathBuf>) -> Option<String> {
    let of = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let name = of("LC_ALL").or_else(|| of("LC_MESSAGES")).or_else(|| of("LANG")).unwrap_or_default();
    let name = name.split(['.', '@']).next().unwrap_or("");
    let short = name.split('_').next().unwrap_or("");
    let near = |s: &str| all.keys().find(|k| !s.is_empty() && k.split('_').next() == Some(s)).cloned();
    let exact = all.contains_key(name).then(|| name.to_owned());
    let english = || all.contains_key("en_US").then(|| "en_US".to_owned());
    exact
        .or_else(|| near(short))
        .or_else(english)
        .or_else(|| near("en"))
        .or_else(|| all.keys().next().cloned())
}

struct Dictionary {
    lib: &'static Hunspell,
    handle: *mut c_void,
    /// Old ones have one byte for each letter, which stands for one of these.
    letters: Option<Vec<char>>,
    is_latin: bool,
}

/// Is a word, or a language, written with Latin letters?
fn is_latin(word: &str) -> bool {
    word.chars().any(|c| c.is_alphabetic() && matches!(c as u32, 0..=0x24F | 0x1E00..=0x1EFF))
}

/// What each byte stands for in an old encoding, such as KOI8-R.
fn letters(encoding: &CStr) -> Vec<char> {
    let mut all: Vec<char> = (0..=255u8).map(char::from).collect();
    // Hunspell has its own way to write these.
    let name = encoding.to_string_lossy().replace("ISO8859", "ISO-8859").replace("microsoft-cp", "CP");
    let Ok(name) = CString::new(name) else { return all };
    // Safety: the counters say how much there is to read and to write.
    unsafe {
        let way = libc::iconv_open(c"UTF-32LE".as_ptr(), name.as_ptr());
        if way as isize == -1 {
            return all;
        }
        for (byte, letter) in all.iter_mut().enumerate().skip(128) {
            let (mut from, mut to) = ([byte as u8], [0; 4]);
            let (mut read, mut write) = (from.as_mut_ptr().cast(), to.as_mut_ptr().cast());
            let (mut left, mut room) = (1, 4);
            // Those that stand for nothing get a sign that no text has.
            let done = libc::iconv(way, &mut read, &mut left, &mut write, &mut room) != usize::MAX;
            *letter = char::from_u32(u32::from_le_bytes(to)).filter(|_| done && room == 0).unwrap_or('\0');
        }
        libc::iconv_close(way);
    }
    all
}

/// Languages with letters of their own.
const OTHERS: [&str; 26] = [
    "ar", "be", "bg", "bn", "el", "fa", "gu", "he", "hi", "hy", "ka", "kk", "kn", "km", "ko", "lo", "mk",
    "ml", "mn", "mr", "ne", "ru", "ta", "te", "th", "uk",
];

impl Dictionary {
    fn open(language: &str, all: &BTreeMap<String, PathBuf>) -> Option<Dictionary> {
        let (lib, words) = (Hunspell::get()?, all.get(language)?);
        let name = |p: PathBuf| CString::new(p.as_os_str().as_bytes()).ok();
        let (rules, words) = (name(words.with_extension("aff"))?, name(words.clone())?);
        // Safety: the names end with zeros, and the handle is checked.
        unsafe {
            let handle = lib.Hunspell_create(rules.as_ptr(), words.as_ptr());
            if handle.is_null() {
                return None;
            }
            let encoding = CStr::from_ptr(lib.Hunspell_get_dic_encoding(handle));
            let is_new = encoding.to_string_lossy().to_uppercase().contains("UTF");
            Some(Dictionary {
                lib,
                handle,
                letters: (!is_new).then(|| letters(encoding)),
                is_latin: !OTHERS.contains(&language.split('_').next().unwrap_or("")),
            })
        }
    }

    fn encode(&self, word: &str) -> Option<CString> {
        let word = word.replace('’', "'");
        if let Some(all) = &self.letters {
            let byte = |c| all.iter().position(|l| *l == c).map(|b| b as u8);
            let bytes: Option<Vec<u8>> = word.chars().map(byte).collect();
            return CString::new(bytes?).ok();
        }
        CString::new(word).ok()
    }

    fn knows(&self, word: &str) -> bool {
        // What it cannot even write it does not judge, nor words of others.
        if is_latin(word) != self.is_latin {
            return true;
        }
        self.encode(word).is_none_or(|w| unsafe { self.lib.Hunspell_spell(self.handle, w.as_ptr()) } != 0)
    }

    fn suggest(&self, word: &str) -> Vec<String> {
        let Some(w) = self.encode(word) else { return vec![] };
        let mut list = null_mut();
        // Safety: the list has as many entries as the call returns.
        unsafe {
            let n = self.lib.Hunspell_suggest(self.handle, &mut list, w.as_ptr());
            let read = |i: c_int| {
                let bytes = CStr::from_ptr(*list.offset(i as isize)).to_bytes();
                match &self.letters {
                    Some(all) => bytes.iter().map(|b| all[*b as usize]).collect(),
                    None => String::from_utf8_lossy(bytes).into_owned(),
                }
            };
            let out = (0..n).map(read).collect();
            if n > 0 {
                self.lib.Hunspell_free_list(self.handle, &mut list, n);
            }
            out
        }
    }
}

/// Words of a text, with apostrophes inside of them.
fn words(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let (start, _) = chars.find(|(_, c)| c.is_alphabetic())?;
        let mut end = start + text[start..].chars().next()?.len_utf8();
        while let Some((i, c)) =
            chars.next_if(|(_, c)| c.is_alphanumeric() || matches!(c, '\'' | '’' | '\u{301}'))
        {
            if c.is_alphanumeric() || c == '\u{301}' {
                end = i + c.len_utf8();
            }
        }
        Some(start..end)
    })
}

/// The thread that has the dictionaries, as reading them takes a while.
static WORKER: LazyLock<Mutex<Sender<Order>>> = LazyLock::new(|| {
    let (send, orders) = channel();
    std::thread::spawn(move || {
        let all = dictionaries();
        let mut open: Vec<(String, Option<Dictionary>)> = vec![];
        for order in orders {
            let wanted = match &order {
                Order::Check(_, l, _) | Order::Suggest(_, l, _) => l.clone(),
            };
            let language = wanted.filter(|l| all.contains_key(l)).or_else(|| usual(&all)).unwrap_or_default();
            if !open.iter().any(|(l, _)| *l == language) {
                // They need some megabytes each.
                open.truncate(1);
                open.insert(0, (language.clone(), Dictionary::open(&language, &all)));
            }
            let d = open.iter().find(|(l, _)| *l == language).and_then(|(_, d)| d.as_ref());
            match order {
                Order::Check(texts, _, done) => {
                    let check = |t: &String| match d {
                        Some(d) => words(t).filter(|r| !d.knows(&t[r.clone()])).collect(),
                        None => vec![],
                    };
                    done(texts.iter().map(check).collect());
                }
                Order::Suggest(word, _, to) => drop(to.send(d.map_or(vec![], |d| d.suggest(&word)))),
            }
        }
    });
    Mutex::new(send)
});

fn order(o: Order) {
    let _ = WORKER.lock().unwrap_or_else(|e| e.into_inner()).send(o);
}

pub fn check(texts: Vec<String>, language: Option<String>, done: Checked) {
    order(Order::Check(texts, language, done));
}

pub fn suggest(word: &str, language: Option<String>) -> Vec<String> {
    let (send, answer) = channel();
    order(Order::Suggest(word.to_owned(), language, send));
    // The menu that shows them should not come late.
    answer.recv_timeout(Duration::from_millis(400)).unwrap_or_default()
}

pub fn languages() -> Vec<String> {
    dictionaries().into_keys().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_words() {
        let text = "It's 'a' «tést» x2 don’t.";
        let all: Vec<_> = words(text).map(|r| &text[r]).collect();
        assert_eq!(all, ["It's", "a", "tést", "x2", "don’t"]);
    }

    #[test]
    fn finds_misspelled_words() {
        if Hunspell::get().is_none() || !languages().iter().any(|l| l == "en_US") {
            return;
        }
        let (send, found) = channel();
        let texts = ["This is a tset.", "It isn’t wrong", ""].map(str::to_owned).to_vec();
        check(texts, Some("en_US".into()), Box::new(move |f| send.send(f).unwrap()));
        assert_eq!(found.recv().unwrap(), [vec![10..14], vec![], vec![]]);
        assert!(suggest("tset", Some("en_US".into())).iter().any(|w| w == "test"));
    }

    #[test]
    fn letters_of_languages() {
        assert!(is_latin("étude") && is_latin("a1") && !is_latin("слово") && !is_latin("漢字"));
    }

    #[test]
    fn old_encodings() {
        assert_eq!(letters(c"ISO8859-1")[0xe9], 'é');
        // Not every system has the others.
        assert!(matches!(letters(c"ISO8859-2")[0xb1], 'ą' | '±'));
        assert!(matches!(letters(c"KOI8-R")[0xc1], 'а' | 'Á'));
    }
}
