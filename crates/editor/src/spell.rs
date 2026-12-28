//! Finds misspelled words with the spell checker of the system. That works in
//! the background and gets each line once, and only lines that are shown.

use crate::app::App;
use crate::cmd_window::set_preference;
use crate::quick::{self, Item};
use crate::region::Region;
use crate::view::ViewId;
use crate::window::WindowId;
use remex_config::Value;
use remex_syntax::Selector;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

/// Gets the places of misspelled words in each text.
pub type Checked = Box<dyn FnOnce(Vec<Vec<Range<usize>>>) + Send>;

/// Longer lines are hardly prose.
const MAX_LINE: usize = 10_000;
/// Lines whose results are kept.
const KEEP: usize = 50_000;
/// Lines that are checked together when looking for the next word.
const STEP: usize = 300;

#[derive(Default)]
pub struct Spelling {
    /// Misspelled words by a hash of line and language.
    lines: HashMap<u64, Rc<[Range<usize>]>>,
    waiting: HashSet<u64>,
    /// For lines that still wait, as most of their words were seen before.
    wrong: HashSet<String>,
    selector: Option<(String, Rc<Selector>)>,
}

enum Line {
    Known(Vec<Range<usize>>),
    /// The hash, the text, and what is probably misspelled.
    New(u64, String, Vec<Range<usize>>),
}

pub fn is_on(app: &App, v: ViewId) -> bool {
    app.view(v).settings.bool("spell_check", false) && !app.view(v).is_widget()
}

/// Settings may name the file of a dictionary, like `en_US.dic`. Without a
/// name the system finds out the language.
fn language(app: &App, v: ViewId) -> Option<String> {
    let name = app.view(v).settings.str("dictionary")?.rsplit('/').next()?;
    let name = name.strip_suffix(".dic").unwrap_or(name);
    (!name.is_empty()).then(|| name.to_owned())
}

/// The misspelled words of a line, as far as they are known.
fn line(app: &mut App, v: ViewId, n: usize) -> Line {
    let language = language(app, v);
    let wanted = app.view(v).settings.str("spelling_selector").unwrap_or("").to_owned();
    if app.spelling.selector.as_ref().is_none_or(|(s, _)| *s != wanted) {
        app.spelling.selector = Some((wanted.clone(), Rc::new(Selector::new(&wanted))));
    }
    let selector = app.spelling.selector.as_ref().expect("just set").1.clone();
    let b = app.buffer_mut(v);
    let range = b.rope.line_range(n);
    if range.is_empty() || range.len() > MAX_LINE {
        return Line::Known(vec![]);
    }
    // Everything that is not to be checked becomes blank.
    let mut text = b.rope.text_lossless(range.clone()).into_bytes();
    let Some((spans, i)) = b.highlighter.spans(&b.rope, n) else { return Line::Known(vec![]) };
    let root = b.highlighter.root_scope();
    let mut from = 0;
    let rest = text.len();
    for (end, scopes) in spans[i].iter().map(|s| (s.end as usize, s.scopes)).chain([(rest, root)]) {
        let end = end.min(rest);
        if end > from && !selector.matches(scopes) {
            text[from..end].fill(b' ');
        }
        from = from.max(end);
    }
    let Ok(text) = String::from_utf8(text) else { return Line::Known(vec![]) };
    if !text.contains(char::is_alphabetic) {
        return Line::Known(vec![]);
    }
    let mut hash = DefaultHasher::new();
    (&text, &language).hash(&mut hash);
    let hash = hash.finish();
    if let Some(found) = app.spelling.lines.get(&hash).cloned() {
        return Line::Known(wanted_words(app, v, &text, range.start, found.iter().cloned()));
    }
    let wrong = &app.spelling.wrong;
    let words = words(&text).filter(|r| wrong.contains(&text[r.clone()])).collect::<Vec<_>>();
    let guess = wanted_words(app, v, &text, range.start, words.into_iter());
    Line::New(hash, text, guess)
}

fn words(text: &str) -> impl Iterator<Item = Range<usize>> {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '\'' | '’');
    text.split(move |c| !is_part(c)).filter(|w| !w.is_empty()).map(move |w| {
        let start = w.as_ptr() as usize - text.as_ptr() as usize;
        start..start + w.len()
    })
}

/// Leaves out names from code, addresses, and words that the user knows.
fn wanted_words(
    app: &App,
    v: ViewId,
    text: &str,
    start: usize,
    found: impl Iterator<Item = Range<usize>>,
) -> Vec<Range<usize>> {
    let s = &app.view(v).settings;
    let known: HashSet<String> = ["added_words", "ignored_words"]
        .iter()
        .flat_map(|k| s.strings(k))
        .map(|w| w.to_lowercase())
        .collect();
    found
        .filter(|r| text.get(r.clone()).is_some_and(|w| !w.is_empty() && !known.contains(&w.to_lowercase())))
        .filter(|r| !is_code(text, r))
        .map(|r| r.start + start..r.end + start)
        .collect()
}

/// Does a word look like a part of a name, a path or an address?
fn is_code(text: &str, r: &Range<usize>) -> bool {
    let is_part =
        |c: char| c.is_alphanumeric() || matches!(c, '_' | '/' | '\\' | '@' | '#' | '$' | '.' | ':');
    let start = r.start
        - text[..r.start].chars().rev().take_while(|c| is_part(*c)).map(char::len_utf8).sum::<usize>();
    let end = r.end + text[r.end..].chars().take_while(|c| is_part(*c)).map(char::len_utf8).sum::<usize>();
    // Marks of a sentence are not part of a name.
    let all = text[start..end].trim_matches(['.', ':', '/']);
    let has_mark = all.contains(|c: char| c.is_numeric() || is_part(c) && !c.is_alphanumeric());
    let inner = all.chars().zip(all.chars().skip(1)).any(|(a, b)| a.is_lowercase() && b.is_uppercase());
    has_mark || inner || (all.chars().count() > 1 && all.chars().all(char::is_uppercase))
}

/// Misspelled words in some lines, and asks for those that are not known.
pub fn in_lines(app: &mut App, v: ViewId, lines: impl IntoIterator<Item = usize>) -> Vec<Range<usize>> {
    in_these(app, v, lines.into_iter().collect())
}

fn in_these(app: &mut App, v: ViewId, lines: Vec<usize>) -> Vec<Range<usize>> {
    let (mut out, mut new) = (Vec::new(), Vec::new());
    for n in lines {
        match line(app, v, n) {
            Line::Known(words) => out.extend(words),
            Line::New(hash, text, guess) => {
                out.extend(guess);
                new.push((hash, text));
            }
        }
    }
    new.retain(|(hash, _)| !app.spelling.waiting.contains(hash));
    if !new.is_empty() {
        check(app, v, new, |_| {});
    }
    // A word is not wrong while it is being typed.
    let view = app.view(v);
    let typed = |r: &Range<usize>| view.selection.iter().any(|c| c.is_empty() && c.b == r.end);
    out.retain(|r| !typed(r));
    out
}

fn check(app: &mut App, v: ViewId, new: Vec<(u64, String)>, then: impl FnOnce(&mut App) + Send + 'static) {
    let language = language(app, v);
    let handle = app.handle();
    app.spelling.waiting.extend(new.iter().map(|n| n.0));
    let texts = new.iter().map(|n| n.1.clone()).collect();
    let done = move |found: Vec<Vec<Range<usize>>>| {
        handle.post(move |app| {
            let s = &mut app.spelling;
            if s.lines.len() > KEEP {
                s.lines.clear();
            }
            let mut found = found.into_iter();
            for (hash, text) in new {
                let words = found.next().unwrap_or_default();
                s.wrong.extend(words.iter().filter_map(|r| text.get(r.clone())).map(str::to_owned));
                s.waiting.remove(&hash);
                s.lines.insert(hash, words.into());
            }
            app.redraw = true;
            then(app);
        });
    };
    app.platform.check_spelling(texts, language, Box::new(done));
}

/// Selects the next misspelled word, or the one before.
pub fn go(app: &mut App, v: ViewId, forward: bool) {
    let caret = app.view(v).selection.first().range();
    let line = app.buffer(v).rope.byte_to_line(if forward { caret.end } else { caret.start });
    // The first line is looked at again at the end, then from its other side.
    let left = app.buffer(v).rope.line_count() + 1;
    seek(app, v, Seek { forward, line, left, from: Some(caret), of: app.buffer(v).change_count });
}

struct Seek {
    forward: bool,
    line: usize,
    /// How many lines there still are to look at.
    left: usize,
    /// Where to start in the first line.
    from: Option<Range<usize>>,
    of: u64,
}

fn seek(app: &mut App, v: ViewId, mut s: Seek) {
    if !app.views.contains_key(&v) || app.buffer(v).change_count != s.of {
        return;
    }
    let count = app.buffer(v).rope.line_count();
    while s.left > 0 {
        let step = |line: usize| if s.forward { (line + 1) % count } else { (line + count - 1) % count };
        let (mut new, mut at) = (Vec::new(), s.line);
        for _ in 0..s.left.min(STEP) {
            let b = app.buffer_mut(v);
            b.highlighter.advance(&b.rope, at, std::time::Duration::from_secs(5));
            match line(app, v, at) {
                Line::New(hash, text, _) => new.push((hash, text)),
                Line::Known(words) if new.is_empty() => {
                    let from = s.from.take();
                    let fits = |r: &&Range<usize>| match &from {
                        Some(c) if s.forward => r.start >= c.end,
                        Some(c) => r.end <= c.start,
                        None => true,
                    };
                    let found =
                        if s.forward { words.iter().find(fits) } else { words.iter().rev().find(fits) };
                    if let Some(r) = found {
                        app.add_jump(v);
                        return app.select(v, vec![Region::new(r.start, r.end)]);
                    }
                    (s.line, s.left) = (step(at), s.left - 1);
                }
                Line::Known(_) => {}
            }
            at = step(at);
        }
        if !new.is_empty() {
            return check(app, v, new, move |app| seek(app, v, s));
        }
    }
    app.status(app.window_of(v), "No misspelled words");
}

/// The misspelled word at the cursor.
pub fn word_at_caret(app: &mut App, v: ViewId) -> Option<(Range<usize>, String)> {
    if !is_on(app, v) {
        return None;
    }
    let at = app.view(v).selection.first();
    let n = app.buffer(v).rope.byte_to_line(at.begin());
    let (Line::Known(words) | Line::New(_, _, words)) = line(app, v, n);
    let word = words.into_iter().find(|r| r.start <= at.begin() && at.end() <= r.end)?;
    let text = app.buffer(v).rope.text(word.clone());
    Some((word, text))
}

pub fn suggestions(app: &App, v: ViewId, word: &str) -> Vec<String> {
    app.platform.suggest_spelling(word, language(app, v))
}

pub fn correct(app: &mut App, v: ViewId, word: &str) {
    if let Some((range, _)) = word_at_caret(app, v) {
        app.edit(v, &[(range, word.as_bytes().to_vec())]);
    }
}

/// Adds a word to one of the lists in the settings.
pub fn learn(app: &mut App, v: ViewId, args: &Value, key: &str) {
    let word = args.str("word").map(str::to_owned).or_else(|| word_at_caret(app, v).map(|w| w.1));
    let Some(word) = word else { return };
    let mut words = app.prefs.global().strings(key);
    if !words.contains(&word) {
        words.push(word);
        words.sort_by_key(|w| w.to_lowercase());
        let words = words.iter().map(|w| w.as_str().into()).collect();
        set_preference(app, key, Some(&Value::Array(words)));
    }
}

/// Lets the user choose the language to check.
pub fn select_dictionary(app: &mut App, w: WindowId) {
    let mut names = app.platform.spelling_languages();
    names.insert(0, String::new());
    let now = app.prefs.global().str("dictionary").unwrap_or("").to_owned();
    let selected = names.iter().position(|n| *n == now).unwrap_or(0);
    let items = names.iter().map(|n| Item::new(if n.is_empty() { "Automatic" } else { n })).collect();
    let pick = Box::new(move |app: &mut App, i: usize| {
        set_preference(app, "dictionary", Some(&names[i].as_str().into()));
    });
    quick::show_with(app, w, "Select language for spelling", items, selected, pick, None, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_code_are_not_words() {
        let code = |text: &str, word: &str| {
            let at = text.find(word).unwrap();
            is_code(text, &(at..at + word.len()))
        };
        for (text, word) in [
            ("see fooBar here", "fooBar"),
            ("my_wrd is", "wrd"),
            ("at src/lbb.rs", "lbb"),
            ("https://exmple.com", "exmple"),
            ("x2qq", "qq"),
            ("the HTTPS thing", "HTTPS"),
            ("mail@exmple", "exmple"),
        ] {
            assert!(code(text, word), "{text}");
        }
        for (text, word) in
            [("a wrng.", "wrng"), ("Wrng: yes", "Wrng"), ("(wrng)", "wrng"), ("ok/ wrng", "wrng")]
        {
            assert!(!code(text, word), "{text}");
        }
        assert_eq!(words("It's a «tést».").map(|r| r.len()).collect::<Vec<_>>(), [4, 1, 5]);
    }
}
