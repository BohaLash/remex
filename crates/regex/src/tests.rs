use super::*;

/// Match text and captures, with `-` for unset groups.
fn m(pattern: &str, text: &str) -> String {
    let re = Regex::new(pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"));
    match re.find(text) {
        None => "no".into(),
        Some(c) => (0..c.len())
            .map(|i| c.get(i).map_or("-".to_owned(), |r| text[r].to_owned()))
            .collect::<Vec<_>>()
            .join("|"),
    }
}

#[test]
fn basics() {
    for (p, t, want) in [
        ("abc", "xxabcx", "abc"),
        ("a.c", "a\nc abc", "abc"),
        ("(?m)a.c", "a\nc", "a\nc"),
        ("a|ab|abc", "abc", "a"),
        ("(a|ab)(c|bcd)", "abcd", "abcd|a|bcd"),
        ("a*?b", "aaab", "aaab"),
        ("(a+)(a)", "aaaa", "aaaa|aaa|a"),
        ("x{2,3}", "xxxx", "xxx"),
        ("x{,2}y", "xxxy", "xxy"),
        ("x{a}", "x{a}", "x{a}"),
        ("(ab){2,}", "ababab", "ababab|ab"),
        ("(ab){1,2}?", "abab", "ab|ab"),
        ("[a-c]+", "xxbcad", "bca"),
        ("[^a-c\\n]+", "ab\nxyz", "xyz"),
        ("[]a]+", "x]a]", "]a]"),
        ("[a\\-z]+", "b-az", "-az"),
        ("[\\w&&[^\\d]]+", "123ab4", "ab"),
        ("[a-z&&[^aeiou]&&[^xyz]]+", "aebcdxz", "bcd"),
        ("[[:alpha:]_]+", "1a_b", "a_b"),
        ("\\h+", "xyzBEEF", "BEEF"),
        ("\\p{Lu}\\p{^Lu}", "aÉé", "Éé"),
        ("\\printf", "a printf", "printf"),
        ("a(?&n)b(?(DEFINE)(?<n>x+))", "axxb", "axxb|-"),
        ("[\\p{Cf}]", "a\u{200b}", "\u{200b}"),
        ("\\x41\\x{1F980}\\u0042", "A🦀B", "A🦀B"),
        ("^b$", "a\nb\nc", "b"),
        ("a\n^", "a\n", "no"),
        ("\\Ab|c\\z", "ab c", "c"),
        ("c\\Z", "c\n", "no"),
        ("c\\Z", "c", "c"),
        ("(?<=b)c\\Z", "bc\n", "c"),
        ("c++\\Z", "c\n", "c"),
        ("", "abc", ""),
        ("(?:)*a", "a", "a"),
    ] {
        assert_eq!(m(p, t), want, "{p} on {t:?}");
    }
}

#[test]
fn flags() {
    assert_eq!(m("(?i)straße", "STRAßE"), "STRAßE");
    assert_eq!(m("(?i:a)b", "Ab AB"), "Ab");
    assert_eq!(m("a(?i)b|c", "aB"), "aB");
    assert_eq!(m("a(?i)b|c", "C"), "C");
    assert_eq!(m("(?x) a b # note\n c", "abc"), "abc");
    assert_eq!(m("(?x:a b)\\ c", "ab c"), "ab c");
    assert_eq!(m("(?i)[a-c]+", "xABC"), "ABC");
    assert_eq!(m("(?i)[^a]", "Ab"), "b");
}

#[test]
fn lookaround() {
    assert_eq!(m("foo(?=bar)", "foobaz foobar"), "foo");
    assert_eq!(m("foo(?!bar)\\w+", "foobar foobaz"), "foobaz");
    assert_eq!(m("(?<=\\$)\\d+", "12 $34"), "34");
    assert_eq!(m("(?<!\\$)\\b\\d+", "$12 34"), "34");
    assert_eq!(m("(?<=a|bcd)x", "bcx bcdx"), "x");
    assert_eq!(m("(?<=é)x", "éx"), "x");
    assert_eq!(m("(?=(\\w+))\\1:", "ab abc:"), "abc:|abc");
    assert_eq!(m("(?!(a))b", "b"), "b|-");
    assert_eq!(m("(?<=^|,)[^,]*", ",b"), "");
}

#[test]
fn oniguruma_extras() {
    assert_eq!(m("(?>a+)ab", "aaab"), "no");
    assert_eq!(m("a++b", "aaab"), "aaab");
    assert_eq!(m("a*+a", "aaa"), "no");
    assert_eq!(m("(['\"]).*?\\1", "x 'a\"b' y"), "'a\"b'|'");
    assert_eq!(m("(?<q>a|b)\\k<q>", "ab bb"), "bb|b");
    assert_eq!(m("(?i)(a)\\1", "aA"), "aA|a");
    assert_eq!(m("\\((?:[^()]|\\g<0>)*\\)", "f(a(b)c) )"), "(a(b)c)");
    assert_eq!(m("(?<p>\\[\\g<p>?\\])", "[[[]]"), "[[]]|[[]]");
    assert_eq!(m("(a)?(?(1)b|c)", "ab"), "ab|a");
    assert_eq!(m("ab\\Kc", "abc"), "c");
    assert_eq!(m("(a*)*", "b"), "|-".replace('-', "").as_str());
    assert_eq!(m("(a|b)*c", "abac"), "abac|a");
}

#[test]
fn anchor_and_first_bytes() {
    let re = Regex::new("\\Gb").unwrap();
    let (mut s, mut c) = (Scratch::default(), Captures::default());
    assert!(re.match_at(b"ab", 1, 1, &mut s, &mut c));
    assert!(!re.match_at(b"ab", 1, 0, &mut s, &mut c));

    let firsts = |p: &str| {
        let re = Regex::new(p).unwrap();
        let set: String = (0..128u8).filter(|&b| re.first_bytes().contains(b)).map(|b| b as char).collect();
        (set, re.can_match_at_end())
    };
    assert_eq!(firsts("(?:ab|c)d"), ("ac".into(), false));
    assert_eq!(firsts("a?b"), ("ab".into(), false));
    assert_eq!(firsts("(?=[xy])[a-x]"), ("x".into(), false));
    assert_eq!(firsts("(?=;)"), (";".into(), false));
    assert_eq!(firsts("$"), ("\n".into(), true));
    assert_eq!(firsts("\\b(?i:if)"), ("Ii".into(), false));
    assert!(firsts("(?!\\w)").1);
    assert!(!firsts("(?!\\w)").0.contains('a'));
}

#[test]
fn errors_and_limits() {
    for p in ["(a", "a)", "[a", "a{3,2}", "\\", "(?<n", "\\p{Nope}", "[z-a]", "(?@a)"] {
        assert!(Regex::new(p).is_err(), "{p} should not compile");
    }
    let start = std::time::Instant::now();
    assert!(!Regex::new("(a+)+$").unwrap().is_match(&("a".repeat(40) + "!")));
    assert!(start.elapsed().as_secs() < 20);
    assert!(Regex::new(&"(".repeat(5000)).is_err());
}

#[test]
fn escaping_round_trips() {
    let nasty = "a.b*[c](d)\\{e}^$|? #-\n~";
    assert!(Regex::new(&escape(nasty)).unwrap().is_full_match(nasty));
    assert!(
        Regex::with_options(&escape(nasty), Options { extended: true, ..Default::default() })
            .unwrap()
            .is_full_match(nasty)
    );
}

#[test]
fn invalid_utf8_is_tolerated() {
    let (mut s, mut c) = (Scratch::default(), Captures::default());
    let re = Regex::new("(?<=.)b\\b").unwrap();
    assert!(re.find_at(b"\xff\xfeb\x80", 0, &mut s, &mut c));
    assert_eq!(c.start(), 2);
}

#[test]
fn searches_as_in_the_find_panel() {
    let find = |pattern: &str, text: &str| {
        let re = Regex::with_options(pattern, Options { search: true, ..Options::default() }).unwrap();
        re.find(text).map(|m| m.start()..m.end())
    };
    assert_eq!(find(r"\h+", "ab \tc"), Some(2..4));
    assert_eq!(find(r"[\h]\H", "ab c"), Some(2..4));
    assert_eq!(find(r"\<a", "ba a"), Some(3..4));
    assert_eq!(find(r"a\>", "ab a"), Some(3..4));
    assert_eq!(find(r"[a&&b]+", "x&b"), Some(1..3));
    assert_eq!(find(r"[^[]+", "[[ab["), Some(2..4));
    assert_eq!(find(r"[[:digit:]x]+", "a1x"), Some(1..3));
    assert_eq!(find(r"\pL+", "1ab"), Some(1..3));
    assert_eq!(find(r"b\'", "b b"), Some(2..3));
}

#[test]
fn colon_in_a_nested_class() {
    let re = Regex::new(r"[^[:$,]b]").unwrap();
    assert_eq!(re.find(":$,xb").map(|m| m.start()), Some(3));
}
