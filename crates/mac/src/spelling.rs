//! The spell checker of macOS, which works in a process of its own.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSSpellChecker, NSTextCheckingOptionKey, NSTextCheckingOrthographyKey};
use objc2_foundation::{NSArray, NSDictionary, NSInteger, NSOrthography, NSRange, NSString};
use objc2_foundation::{NSTextCheckingResult, NSTextCheckingType};
use remex_editor::spell::Checked;
use std::cell::Cell;
use std::ops::Range;
use std::ptr::NonNull;

pub fn check(texts: &[String], language: Option<String>, done: Checked) {
    let checker = NSSpellChecker::sharedSpellChecker();
    // One text with empty lines in between, so that none belongs to another.
    let all = texts.join("\n\n");
    let starts: Vec<usize> = (texts.iter())
        .scan(0, |at, t| {
            let start = *at;
            *at += t.len() + 2;
            Some(start)
        })
        .collect();
    let string = NSString::from_str(&all);
    let range = NSRange::new(0, string.length());
    let options = known(&checker, language).map(|l| {
        let orthography = NSOrthography::defaultOrthographyForLanguage(&l);
        let orthography: &AnyObject = &orthography;
        // Safety: this is a constant of the system.
        let key: &NSTextCheckingOptionKey = unsafe { NSTextCheckingOrthographyKey };
        NSDictionary::from_slices(&[key], &[orthography])
    });
    let done = Cell::new(Some(done));
    let finish = move |_: NSInteger, found: NonNull<NSArray<NSTextCheckingResult>>, _: NonNull<_>, _| {
        // Safety: the array lives as long as this call.
        let found = unsafe { found.as_ref() };
        let places = found.iter().map(|r| r.range()).filter(|r| r.length > 0);
        if let Some(done) = done.take() {
            done(sort(&all, &starts, places));
        }
    };
    let finish = RcBlock::new(finish);
    // Safety: the option has the type that its key asks for. The block is
    // called once, on any thread, and has only what may move there.
    unsafe {
        checker.requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
            &string,
            range,
            NSTextCheckingType::Spelling.0,
            options.as_deref(),
            0,
            Some(&finish),
        );
    }
}

/// Turns places in the whole text, in units of UTF-16, into those of each.
fn sort(all: &str, starts: &[usize], places: impl Iterator<Item = NSRange>) -> Vec<Vec<Range<usize>>> {
    let mut out = vec![vec![]; starts.len()];
    let mut places: Vec<_> = places.collect();
    places.sort_by_key(|r| r.location);
    let (mut unit, mut byte) = (0, 0);
    let mut to_byte = |to: usize| {
        for c in all[byte..].chars() {
            if unit >= to {
                break;
            }
            (unit, byte) = (unit + c.len_utf16(), byte + c.len_utf8());
        }
        byte
    };
    for r in places {
        let (a, b) = (to_byte(r.location), to_byte(r.location + r.length));
        let i = starts.partition_point(|s| *s <= a) - 1;
        out[i].push(a - starts[i]..b - starts[i]);
    }
    out
}

/// The name that the system has for a language, if it has it.
fn known(checker: &NSSpellChecker, language: Option<String>) -> Option<Retained<NSString>> {
    let wanted = language?;
    checker.availableLanguages().iter().find(|l| l.to_string() == wanted)
}

pub fn suggest(word: &str, language: Option<String>) -> Vec<String> {
    let checker = NSSpellChecker::sharedSpellChecker();
    let text = NSString::from_str(word);
    let language = known(&checker, language).unwrap_or_else(|| checker.language());
    let range = NSRange::new(0, text.length());
    let found = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(
        range,
        &text,
        Some(&language),
        0,
    );
    found.map_or(vec![], |f| f.iter().map(|w| w.to_string()).collect())
}

pub fn languages() -> Vec<String> {
    let list = NSSpellChecker::sharedSpellChecker().availableLanguages();
    list.iter().map(|l| l.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn places_are_those_of_each_text() {
        let texts = ["é𝄞 bad", "", "bad ü bad"];
        let all = texts.join("\n\n");
        let r = NSRange::new;
        assert_eq!(
            sort(&all, &[0, 12, 14], [r(4, 3), r(17, 3), r(11, 3)].into_iter()),
            [vec![7..10], vec![], vec![0..3, 7..10]]
        );
    }

    /// Needs the dictionary of macOS.
    #[test]
    #[ignore = "asks the system"]
    fn finds_misspelled_words() {
        for language in [None, Some("en".to_owned()), Some("no such".to_owned())] {
            let (tx, rx) = channel();
            let texts = ["This is a sentense with one mistake.", "All is right here.", "Anothr one"];
            check(&texts.map(str::to_owned), language, Box::new(move |f| tx.send(f).unwrap()));
            let found = rx.recv_timeout(Duration::from_secs(20)).unwrap();
            assert_eq!(found, [vec![10..18], vec![], vec![0..6]]);
        }
        assert!(suggest("sentense", None).contains(&"sentence".to_owned()));
        assert!(languages().iter().any(|l| l == "en"));
    }
}
