use crate::*;
use remex_config::Packages;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Builds a set from `(path below Packages/, text)` pairs.
fn set(files: &[(&str, &str)]) -> Arc<SyntaxSet> {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("remex-syntax-{}-{n}", std::process::id()));
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let packages = Packages::load(None, &root.join("none"), &root, &[]);
    let set = SyntaxSet::load(Arc::new(packages), vec![]);
    // Load everything now, the files are about to vanish.
    let set = Arc::new(set);
    for s in set.syntaxes() {
        Parser::new(set.clone()).parse_text(&s.path, "warm up\n");
    }
    set
}

/// Scopes of each run of text, as `text=scopes` without the root scope.
fn scopes(set: &Arc<SyntaxSet>, path: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (line, spans) in text.split_inclusive('\n').zip(Parser::new(set.clone()).parse_text(path, text)) {
        let mut at = 0;
        for s in spans {
            let names = scope_names(s.scopes);
            out.push(format!("{}={}", line[at..s.end as usize].trim_end_matches('\n'), names[1..].join(" ")));
            at = s.end as usize;
        }
    }
    out.retain(|s| !s.starts_with('=') && !s.ends_with('='));
    out
}

const C: &str = r#"%YAML 1.2
---
name: C
scope: source.c
version: 2
file_extensions: [c, h]
first_line_match: ^/\* C
variables:
  ident: '[a-z_]+'
contexts:
  prototype:
    - match: //
      scope: punctuation.comment
      push:
        - meta_scope: comment.line
        - match: $\n?
          pop: 1
  main:
    - match: \b(if|else)\b
      scope: keyword
    - match: '"'
      push: string
    - match: <<({{ident}})
      captures: {1: tag}
      push:
        - meta_include_prototype: false
        - meta_content_scope: heredoc
        - match: ^\1$
          scope: tag
          pop: 1
    - match: \(
      branch_point: group
      branch: [call, tuple]
    - match: js`
      embed: scope:source.js
      embed_scope: embedded.js
      escape: '`'
      escape_captures: {0: end}
  call:
    - meta_scope: call
    - match: \)
      pop: 1
    - match: ','
      fail: group
  tuple:
    - meta_scope: tuple
    - match: \)
      pop: 1
  string:
    - meta_include_prototype: false
    - meta_scope: string
    - meta_content_scope: content
    - match: \\.
      scope: escape
    - match: '"'
      scope: quote
      pop: 1
"#;

const JS: &str = "name: JS\nscope: source.js\nversion: 2\nfile_extensions: [js]\ncontexts:\n  main:\n    - match: \\{\n      set: \n        - meta_scope: block\n        - match: \\w+\n          scope: word\n";

const CPP: &str = "name: C++\nscope: source.cpp\nversion: 2\nextends: Packages/C/C.sublime-syntax\nfile_extensions: [cpp]\nvariables:\n  ident: '[A-Z]+'\ncontexts:\n  main:\n    - meta_prepend: true\n    - match: class\n      scope: storage\n";

fn c() -> Arc<SyntaxSet> {
    set(&[("C/C.sublime-syntax", C), ("JS/JS.sublime-syntax", JS), ("C/C++.sublime-syntax", CPP)])
}

const P: &str = "Packages/C/C.sublime-syntax";

#[test]
fn contexts_and_meta_scopes() {
    let s = c();
    assert_eq!(
        scopes(&s, P, "if x // \"no\n"),
        ["if=keyword", "//=comment.line punctuation.comment", " \"no=comment.line"]
    );
    assert_eq!(
        scopes(&s, P, "\"a\\n//\" else\n"),
        [
            "\"=string",
            "a=string content",
            "\\n=string content escape",
            "//=string content",
            "\"=string quote",
            "else=keyword"
        ]
    );
}

#[test]
fn popping_refers_to_the_pushing_match() {
    assert_eq!(
        scopes(&c(), P, "<<eof\nif\neofx\neof\nif\n"),
        ["eof=tag", "if=heredoc", "eofx=heredoc", "eof=tag", "if=keyword"]
    );
}

#[test]
fn failed_branches_rewind_across_lines() {
    let s = c();
    assert_eq!(scopes(&s, P, "(a\nb)\n"), ["(a=call", "b)=call"]);
    assert_eq!(scopes(&s, P, "(a\nb, c)\n"), ["(a=tuple", "b, c)=tuple"]);
}

#[test]
fn embed_survives_set_and_ends_at_the_escape() {
    assert_eq!(
        scopes(&c(), P, "js`{ab\ncd` if\n"),
        [
            "{=embedded.js block",
            "ab=embedded.js block word",
            "cd=embedded.js block word",
            "`=end",
            "if=keyword"
        ]
    );
}

#[test]
fn inheritance_overrides_variables() {
    let s = c();
    let p = "Packages/C/C++.sublime-syntax";
    assert_eq!(
        scopes(&s, p, "class if <<EOF <<eof\n"),
        ["class=storage", "if=keyword", "EOF=tag", " <<eof=heredoc"]
    );
}

#[test]
fn endless_loops_are_broken() {
    let looping = "name: L\nscope: source.l\ncontexts:\n  main:\n    - match: ''\n      push: a\n  a:\n    - match: (?=x)\n      pop: true\n    - match: x\n      scope: x\n    - match: ''\n      set: a\n";
    let s = set(&[("L/L.sublime-syntax", looping)]);
    assert_eq!(scopes(&s, "Packages/L/L.sublime-syntax", "x\n"), ["x=x"]);
    // Must simply terminate.
    scopes(&s, "Packages/L/L.sublime-syntax", "abc x\n\n");
}

#[test]
fn textmate_grammars() {
    let tm = "<plist version=\"1.0\"><dict><key>name</key><string>T</string><key>scopeName</key><string>source.t</string>\
      <key>fileTypes</key><array><string>t</string></array><key>patterns</key><array>\
      <dict><key>begin</key><string>(['\"])</string><key>end</key><string>\\1</string><key>name</key><string>string</string>\
      <key>contentName</key><string>content</string>\
      <key>endCaptures</key><dict><key>0</key><dict><key>name</key><string>end</string></dict></dict></dict>\
      <dict><key>include</key><string>#kw</string></dict></array>\
      <key>repository</key><dict><key>kw</key><dict><key>match</key><string>\\bif\\b</string><key>name</key><string>keyword</string></dict></dict></dict></plist>";
    let s = set(&[("T/T.tmLanguage", tm)]);
    assert_eq!(s.by_file_name("a.t").unwrap().name, "T");
    assert_eq!(
        scopes(&s, "Packages/T/T.tmLanguage", "if 'a\" if'\n"),
        ["if=keyword", "'=string", "a\" if=string content", "'=string end"]
    );
}

#[test]
fn detection() {
    let s = c();
    assert_eq!(s.detect(Some("x.tar.c"), "").unwrap().name, "C");
    assert_eq!(s.detect(Some("x.CPP"), "").unwrap().name, "C++");
    assert_eq!(s.detect(Some("noext"), "/* C */").unwrap().name, "C");
    assert!(s.detect(Some("noext"), "hello").is_none());
    let json = index_to_json(s.syntaxes());
    let v = remex_config::json::parse(&json).unwrap();
    let back: Vec<_> = v.items().iter().map(|v| SyntaxInfo::from_value(v).unwrap()).collect();
    assert_eq!(back, s.syntaxes());
}

#[test]
fn states_converge_after_an_edit() {
    let s = c();
    let states = |text: &str| {
        let lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
        let mut p = Parser::new(s.clone());
        let mut out = Vec::new();
        p.run(
            p.start(P),
            0,
            &mut |i, text| {
                text.extend(lines.get(i).map_or(&[][..], |l| l.as_bytes()));
                i < lines.len()
            },
            &mut |_, _, st| {
                out.push(st.clone());
                true
            },
        );
        out
    };
    let (a, b) = (states("x\n\"open\nclose\"\ny\n"), states("x\nz\nclose\"\ny\n"));
    assert!(a[0] == b[0] && a[1] != b[1] && a[2] != b[2]);
    assert!(states("(a\nif)\nz\n")[2] == states("(b\nif)\nz\n")[2]);
}

#[test]
fn selectors() {
    let stack = ["source.python", "meta.function.python", "string.quoted.double.python"];
    let score = |s: &str| Selector::new(s).score_names(&stack);
    for hit in [
        "",
        "source",
        "source string",
        "source.python string.quoted",
        "string - comment",
        "comment, string",
        "source & string",
        "(comment | string) - source.js",
        "source.python (string, comment)",
        "- comment",
    ] {
        assert!(score(hit).is_some(), "{hit:?} should match");
    }
    for miss in
        ["src", "source.py", "string source", "string - source", "- string", "comment", "source & comment"]
    {
        assert!(score(miss).is_none(), "{miss:?} should not match");
    }
    assert!(score("string") > score("source.python meta.function"));
    assert!(score("string.quoted") > score("string"));
    assert!(score("source string") > score("string"));
}

#[test]
fn the_last_package_of_the_alphabet_gets_a_file() {
    let syntax = |ext: &str| {
        format!("%YAML 1.2\n---\nfile_extensions: [{ext}]\nscope: source.x\ncontexts:\n  main: []\n")
    };
    let (both, one) = (syntax("one, two"), syntax("one"));
    let s = set(&[
        ("Zoo/Z.sublime-syntax", &one),
        ("User/U.sublime-syntax", &both),
        ("abc/A.sublime-syntax", &both),
    ]);
    assert_eq!(s.detect(Some("x.one"), "").unwrap().path, "Packages/Zoo/Z.sublime-syntax");
    assert_eq!(s.detect(Some("x.two"), "").unwrap().path, "Packages/User/U.sublime-syntax");
}

/// Pieces of a text in the bundled CSV syntaxes, with a mark for each column, or
/// for numbers, delimiters and the header.
fn csv(name: &str, text: &str) -> String {
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core");
    let packages = Packages::load(None, std::path::Path::new("/nonexistent"), &core, &[]);
    let set = Arc::new(SyntaxSet::load(Arc::new(packages), vec![]));
    for s in set.syntaxes().iter().filter(|s| s.path.starts_with("Packages/CSV/")) {
        assert_eq!(set.problems(&s.path), Vec::<String>::new(), "{}", s.path);
    }
    let marked = scopes(&set, &format!("Packages/CSV/{name}.sublime-syntax"), text);
    let mark = |s: &String| {
        let (text, scopes) = s.rsplit_once('=').unwrap();
        let kind = scopes.split(' ').next_back().unwrap();
        let kind = scopes.strip_prefix("meta.column.").map_or(kind, |s| &s[..1]);
        match kind {
            "punctuation.separator.csv" => " ".to_owned(),
            "constant.numeric.csv" => format!("#{text}"),
            "entity.other.attribute-name.csv" => format!("^{text}"),
            k if k.len() == 1 => format!("{k}{text}"),
            _ => text.to_owned(),
        }
    };
    marked.iter().map(mark).collect()
}

#[test]
fn csv_columns() {
    let rainbow = |text| csv("CSV (Rainbow)", text);
    assert_eq!(rainbow("a,b\n\"x, y\",5\"\n"), "1a 2b1\"x, y\" 25\"");
    assert_eq!(rainbow("a,\"two\nlines\",c\nd,e\n"), "1a 2\"two2lines\" 3c1d 2e");
    assert_eq!(rainbow("1,5;2|3;\"a;b\"\n"), "11,5;2 23;\"a;b\"");
    assert_eq!(rainbow("\nx, y\tz\na;b\tc\n"), "1x, y 2z1a;b 2c");
    assert_eq!(rainbow("1,2,3,4,5,6,7,8,9\n"), "11 22 33 44 55 66 77 88 19");
}

#[test]
fn csv_header_and_numbers() {
    let simple = |text| csv("CSV", text);
    assert_eq!(simple("name;size\nx;1,5\n"), "^name ^size #1,5");
    assert_eq!(simple("x,7\ny,-2e3\n"), " #7 #-2e3");
}
