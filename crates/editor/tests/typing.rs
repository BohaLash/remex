mod common;
use common::Test;
use remex_editor::spell;

#[test]
fn pairs_and_indentation() {
    let mut t = Test::new("pairs");
    t.open("Rust", "|");
    t.type_("fn a(");
    t.expect("fn a(|)");
    t.type_(") {");
    t.expect("fn a() {|}");
    t.type_("\n");
    t.expect("fn a() {\n\t|\n}");
    t.type_("b(\"x");
    t.expect("fn a() {\n\tb(\"x|\")\n}");
    t.type_("\")");
    t.expect("fn a() {\n\tb(\"x\")|\n}");
    t.type_(";\n");
    t.expect("fn a() {\n\tb(\"x\");\n\t|\n}");
    t.keys("backspace backspace");
    t.expect("fn a() {\n\tb(\"x\");|\n}");
}

#[test]
fn closing_brace_unindents() {
    let mut t = Test::new("unindent");
    let v = t.open("C", "int f() {\n\tif (x) {\n\t\ty();|");
    t.app.view_mut(v).settings.set("auto_match_enabled", false.into());
    t.type_("\n}");
    t.expect("int f() {\n\tif (x) {\n\t\ty();\n\t}|");
    // Not on a line that someone else indented.
    t.app.view_mut(v).made_lines.clear();
    t.set(v, "{\n\t{\n\t\ty();\n\t\t|");
    t.type_("}");
    t.expect("{\n\t{\n\t\ty();\n\t\t}|");
}

#[test]
fn selections_are_wrapped() {
    let mut t = Test::new("wrap");
    t.open("Python", "x = «abc» + «d»\n");
    t.type_("(");
    t.expect("x = («abc») + («d»)\n");
    t.type_("\"");
    t.expect("x = (\"«abc»\") + (\"«d»\")\n");
    t.keys("primary+z");
    t.expect("x = («abc») + («d»)\n");
    t.keys("primary+z primary+shift+z");
    t.expect("x = («abc») + («d»)\n");
}

#[test]
fn many_cursors() {
    let mut t = Test::new("cursors");
    t.open("", "one two one\nthree one\n");
    t.keys("primary+d primary+d primary+d");
    t.expect("«one» two «one»\nthree «one»\n");
    t.type_("1");
    t.expect("1| two 1|\nthree 1|\n");
    t.keys("primary+z");
    t.expect("«one» two «one»\nthree «one»\n");
    t.keys("escape");
    t.expect("«one» two one\nthree one\n");
    t.keys("primary+a primary+shift+l");
    t.expect("«one two one»\n«three one»\n");
}

#[test]
fn expands_words_only() {
    let mut t = Test::new("words");
    t.open("", "a|b xab ab\n");
    t.keys("primary+d primary+d");
    t.expect("«ab» xab «ab»\n");
    t.set(t.app.focused_view().unwrap(), "«ab» xab ab\n");
    t.keys("primary+d");
    t.expect("«ab» x«ab» ab\n");
    t.keys("primary+k");
    let message = |t: &Test| t.app.window(t.w).unwrap().message.clone().unwrap().0;
    assert!(message(&t).ends_with('…'));
    t.keys("primary+d");
    assert_eq!(message(&t), "");
    t.expect("«ab» xab «ab»\n");
}

#[test]
fn smart_expansion() {
    let mut t = Test::new("smart");
    let mut steps = |syntax: &str, from: &str, expected: &[&str]| {
        let v = t.open(syntax, from);
        for text in expected {
            t.run("expand_selection", r#"{"to": "smart"}"#);
            let r = t.app.view(v).selection.to_vec()[0].range();
            assert_eq!(t.app.buffer(v).rope.text(r), *text, "{from}");
        }
    };
    steps("Python", "x = f|(a, [b])\n", &["(a, [b])", "f(a, [b])", "x = f(a, [b])", "x = f(a, [b])\n"]);
    steps("Python", "f(a, [b]|)\n", &["[b]", "a, [b]", "(a, [b])", "f(a, [b])"]);
    steps(
        "Python",
        "class A:\n    def f(self):\n        # A note.\n        if se|lf.ok:\n            go('a b')\n\n    b = 1\n",
        &[
            "self",
            "self.ok",
            "if self.ok",
            "if self.ok:",
            "if self.ok:\n            go('a b')",
            "def f(self):\n        # A note.\n        if self.ok:\n            go('a b')",
            "class A:\n    def f(self):\n        # A note.\n        if self.ok:\n            go('a b')\n\n    b = 1",
        ],
    );
    steps("Python", "x = 1  # so|me note\n", &["some", "some note", "# some note", "x = 1  # some note"]);
    let code = "const a = b.c(d => {\n  if (d) {\n    e('one t|wo', 3);\n  }\n}).f;\n";
    let inner = "\n    e('one two', 3);\n  ";
    let block = "{\n    e('one two', 3);\n  }";
    let arrow = "d => {\n  if (d) {\n    e('one two', 3);\n  }\n}";
    steps(
        "JavaScript",
        code,
        &[
            "one two",
            "'one two'",
            "'one two', 3",
            "('one two', 3)",
            "e('one two', 3)",
            "e('one two', 3);",
            inner,
            block,
        ],
    );
    let v = t.open("JavaScript", code);
    let mut all = Vec::new();
    for _ in 0..30 {
        t.run("expand_selection", r#"{"to": "smart"}"#);
        let r = t.app.view(v).selection.to_vec()[0].range();
        all.push(t.app.buffer(v).rope.text(r));
    }
    for text in [&format!("if (d) {block}"), arrow, &format!("const a = b.c({arrow}).f;")] {
        assert!(all.iter().any(|s| s == text), "{text}: {all:#?}");
    }
    // Never one bracket without the other.
    for text in &all {
        for (a, b) in [('(', ')'), ('{', '}')] {
            assert_eq!(text.matches(a).count(), text.matches(b).count(), "{text}");
        }
    }
}

#[test]
fn smart_expansion_in_markup_and_lists() {
    let mut t = Test::new("smart-markup");
    for (syntax, from, expected) in [
        (
            "HTML",
            "<div>\n  <p class=\"a |b\">x <b>y</b></p>\n</div>\n",
            &[
                "a b",
                "\"a b\"",
                "class=\"a b\"",
                "<p class=\"a b\">",
                "<p class=\"a b\">x <b>y</b></p>",
                "\n  <p class=\"a b\">x <b>y</b></p>\n",
                "<div>\n  <p class=\"a b\">x <b>y</b></p>\n</div>",
            ][..],
        ),
        ("CSS", "a { color: r|ed; top: 0 }\n", &["red", "color: red", "color: red;"]),
        (
            "JSON",
            "[\n  {\"a\": 1|},\n  {\"b\": 2}\n]\n",
            &["1", "\"a\": 1", "{\"a\": 1}", "{\"a\": 1},", "\n  {\"a\": 1},\n  {\"b\": 2}\n"],
        ),
        ("Rust", "pri|ntln!(\"a\");\n", &["println", "println!", "println!(\"a\")", "println!(\"a\");"]),
        ("", "one two|\nthree\n\nfour\n", &["two", "one two", "one two\nthree", "one two\nthree\n\nfour\n"]),
    ] {
        let v = t.open(syntax, from);
        for text in expected {
            t.run("expand_selection", r#"{"to": "smart"}"#);
            let r = t.app.view(v).selection.to_vec()[0].range();
            assert_eq!(t.app.buffer(v).rope.text(r), *text, "{from}");
        }
    }
}

/// After nothing but blanks, a new line gets the same blanks.
#[test]
fn several_line_breaks() {
    let mut t = Test::new("breaks");
    for (from, to) in [
        ("def f():\n    x = 1\n|", "def f():\n    x = 1\n\n\n|"),
        ("def f():\n |   x = 1\n", "def f():\n \n\n |   x = 1\n"),
        ("def f():|\n    x = 1\n", "def f():\n\n    |\n    x = 1\n"),
    ] {
        let v = t.open("Python", from);
        t.app.view_mut(v).options.spaces = true;
        t.run("insert", r#"{"characters": "\n\n"}"#);
        t.expect(to);
    }
}

/// One history for text and selections.
#[test]
fn soft_undo() {
    let mut t = Test::new("soft-undo");
    t.open("", "one| two\n");
    let right = r#"{"by": "characters", "forward": true}"#;
    t.type_("a");
    t.run("move", right);
    t.run("move", right);
    t.type_("b");
    t.run("expand_selection", r#"{"to": "word"}"#);
    t.expect("onea «tbwo»\n");
    for text in ["onea tb|wo\n", "onea t|wo\n", "onea| two\n", "one| two\n"] {
        t.run("soft_undo", "null");
        t.expect(text);
    }
    for text in ["onea| two\n", "onea t|wo\n", "onea tb|wo\n", "onea «tbwo»\n"] {
        t.run("soft_redo", "null");
        t.expect(text);
    }
    // The other one passes over the moves, and both know what the other did.
    t.run("undo", "null");
    t.expect("onea t|wo\n");
    t.run("undo", "null");
    t.expect("one| two\n");
    t.run("soft_redo", "null");
    t.run("soft_redo", "null");
    t.expect("onea t|wo\n");
    // Moving does not take away what can be redone.
    t.run("move", right);
    t.run("redo", "null");
    t.expect("onea tb|wo\n");
}

#[test]
fn undo_groups_words() {
    let mut t = Test::new("undo");
    t.open("", "|");
    t.type_("hello world");
    t.keys("primary+z");
    t.expect("hello|");
    t.keys("primary+z");
    t.expect("|");
    t.keys("primary+shift+z primary+shift+z");
    t.expect("hello world|");
}

#[test]
fn line_commands() {
    let mut t = Test::new("lines");
    let v = t.open("Python", "b|\na\nc\n");
    t.keys("primary+shift+d");
    t.expect("b\nb|\na\nc\n");
    t.keys("ctrl+shift+k");
    t.expect("b\n|a\nc\n");
    t.run("swap_line_down", "");
    t.expect("b\nc\n|a\n");
    t.keys("primary+/");
    t.expect("b\nc\n# |a\n");
    t.keys("primary+/");
    t.expect("b\nc\n|a\n");
    t.keys("primary+a");
    t.run("sort_lines", "");
    assert_eq!(t.app.text(v), "a\nb\nc\n");
    t.set(v, "|a\n  b\n");
    t.keys("primary+shift+j");
    t.expect("a| b\n");
    t.set(v, "if x:\n    y|\n");
    t.run("detect_indentation", "");
    t.keys("primary+enter");
    t.expect("if x:\n    y\n    |\n");
    t.keys("primary+shift+enter");
    t.expect("if x:\n    y\n    |\n    \n");
}

#[test]
fn comments_follow_the_syntax() {
    let mut t = Test::new("comments");
    t.open("HTML", "<p>|x</p>\n<script>\nlet a;\n</script>\n");
    t.keys("primary+/");
    t.expect("<!-- <p>|x</p> -->\n<script>\nlet a;\n</script>\n");
    t.keys("primary+/");
    let v = t.app.focused_view().unwrap();
    t.set(v, "<script>\nle|t a;\n</script>\n");
    t.keys("primary+/");
    t.expect("<script>\n// le|t a;\n</script>\n");
}

#[test]
fn copies_whole_lines() {
    let mut t = Test::new("copy");
    t.open("", "a|b\ncd\n");
    t.keys("primary+c down primary+v");
    t.expect("ab\nab\nc|d\n");
    t.set(t.app.focused_view().unwrap(), "«x» «y»\n");
    t.keys("primary+x");
    t.expect("| |\n");
    t.keys("primary+v");
    t.expect("x| y|\n");
}

#[test]
fn snippets_have_fields() {
    let mut t = Test::new("snippets");
    let v = t.open("", "|");
    t.run("insert_snippet", r#"{"contents": "for ${1:i} in ${2:list}:\n\t$1$0"}"#);
    t.expect("for «i» in list:\n\ti|".replace("i|", "«i»").as_str());
    t.type_("k");
    t.keys("tab");
    t.expect("for k in «list»:\n\tk");
    t.type_("all");
    t.keys("tab");
    t.expect("for k in all:\n\tk|");
    t.set(v, "|");
}

#[test]
fn completes_words() {
    let mut t = Test::new("complete");
    let v = t.open("Python", "wonderful = wander\nwo|");
    t.type_("n");
    assert!(t.until(|a| a.completions.is_visible(v)));
    t.keys("enter");
    t.expect("wonderful = wander\nwonderful|");
    t.type_(" wnd");
    t.keys("tab");
    t.expect("wonderful = wander\nwonderful wander|");
}

/// Snippets can stay out of the list that opens by itself.
#[test]
fn snippets_among_completions() {
    let mut t = Test::new("complete-snippets");
    let snippet = "<snippet><content>one two</content><tabTrigger>wool</tabTrigger></snippet>";
    t.file("Packages/User/a.sublime-snippet", snippet);
    t.app.reload_packages();
    for (setting, count) in [(true, 2), (false, 1)] {
        let v = t.open("", "woolen\nwo|");
        t.app.view_mut(v).settings.set("auto_complete_include_snippets_when_typing", setting.into());
        t.app.view_mut(v).settings.set("auto_complete_selector", "text".into());
        t.type_("o");
        assert!(t.until(|a| a.completions.is_visible(v)));
        assert_eq!(t.app.completions.shown.len(), count, "{setting}");
        t.run("hide_auto_complete", "null");
        t.run("auto_complete", "null");
        assert_eq!(t.app.completions.shown.len(), 2, "{setting}");
    }
}

#[test]
fn selects_by_structure() {
    let mut t = Test::new("structure");
    let v = t.open("JavaScript", "f(a, [b|c, \"d e\"]);\n");
    t.keys("primary+shift+a");
    t.expect("f(a, [«bc», \"d e\"]);\n");
    t.keys("ctrl+shift+m");
    t.expect("f(a, [«bc, \"d e\"»]);\n");
    t.keys("ctrl+shift+m");
    t.expect("f(a, «[bc, \"d e\"]»);\n");
    t.set(v, "f(|a, [b]);\n");
    t.keys("ctrl+m");
    t.expect("f(a, [b]|);\n");
    t.keys("primary+l");
    t.expect("«f(a, [b]);\n»");
}

#[test]
fn blocks_and_tags() {
    let mut t = Test::new("blocks");
    let v = t.open("C", "if (x) |\n\ty();\n\tz();\nend();\n");
    t.type_("{");
    t.expect("if (x) {|\n\ty();\n\tz();\n}\nend();\n");
    t.set(v, "/**|\n */\n");
    t.type_("\na\nb");
    t.expect("/**\n * a\n * b|\n */\n");
    t.open("HTML", "<div><b>x|\n");
    t.type_("</");
    t.expect("<div><b>x</b>|\n");
    t.run("close_tag", "");
    t.expect("<div><b>x</b></div>|\n");
}

#[test]
fn macros() {
    let mut t = Test::new("macros");
    t.open("", "|a\nb\nc\n");
    t.run("toggle_record_macro", "");
    t.type_("- ");
    t.keys("down");
    t.run("move_to", r#"{"to": "hardbol"}"#);
    t.run("toggle_record_macro", "");
    t.run("run_macro", "");
    t.expect("- a\n- b\n|c\n");
}

#[test]
fn folds() {
    let mut t = Test::new("fold");
    let v = t.open("Rust", "fn a() {\n\tlet |b;\n}\nfn c() {\n\td();\n}\n");
    t.run("fold", "");
    let shown = |t: &Test| t.app.view(v).row_count();
    assert_eq!(shown(&t), 5);
    t.run("unfold_all", "");
    assert_eq!(shown(&t), 7);
    t.run("fold_by_level", r#"{"level": 1}"#);
    assert_eq!(shown(&t), 5);
}

#[test]
fn inverts_the_selection() {
    // As Sublime Text answers.
    for (text, inverted) in [
        ("one «two»\nthree\n", "«one »two«\nthree\n»"),
        ("a|bc", "«a»«bc»"),
        ("«abc»", "|abc"),
        ("«ab»cd«ef»", "ab«cd»ef"),
    ] {
        let mut t = Test::new("invert");
        t.open("", text);
        t.run("invert_selection", "");
        t.expect(inverted);
    }
}

#[test]
fn glues_steps() {
    let mut t = Test::new("glue");
    let v = t.open("", "abc|");
    let undo = |t: &mut Test, text: &str| {
        t.run("undo", "");
        t.expect(text);
    };
    t.run("mark_undo_groups_for_gluing", "");
    t.type_("X");
    t.run("left_delete", "");
    t.type_("YZ");
    t.run("glue_marked_undo_groups", "");
    let (name, args, _) = t.app.buffer(v).history(0, false).unwrap();
    assert_eq!((name.as_str(), args.get("commands").unwrap().items().len()), ("sequence", 3));
    undo(&mut t, "abc|");
    t.run("redo", "");
    t.expect("abcYZ|");
    // Without a mark nothing happens, and typing begins a new step.
    t.type_("1");
    t.run("glue_marked_undo_groups", "");
    undo(&mut t, "abcYZ|");
    // The last mark counts, but only the first one with `maybe`.
    for (mark, left) in [("mark", "abcYZ1"), ("maybe_mark", "abcYZ12")] {
        let mark = format!("{mark}_undo_groups_for_gluing");
        t.type_("1");
        t.run("add_jump_record", "");
        t.type_("2");
        t.run(&mark, "");
        t.run("left_delete", "");
        t.run(&mark, "");
        t.type_("3");
        t.run("left_delete", "");
        t.run("glue_marked_undo_groups", "");
        undo(&mut t, &format!("{left}|"));
        while t.shown() != "abcYZ|" {
            t.run("undo", "");
        }
    }
}

#[test]
fn brackets_in_strings_do_not_count() {
    let mut t = Test::new("brackets-in-strings");
    t.open("C++", "[\"(a|b)\", c]");
    t.run("expand_selection", r#"{"to": "brackets"}"#);
    t.expect("[«\"(ab)\", c»]");
}

#[test]
fn far_brackets_are_found_bit_by_bit() {
    use remex_editor::cmd_select::{Brackets, pair_at};
    use std::time::Duration;
    let mut t = Test::new("brackets");
    let body = "\tlet s = \"}\"; // }\n\tb([1], {2});\n".repeat(3000);
    let v = t.open("Rust", &format!("fn a() {{\n{body}|}}\n"));
    let close = "fn a() {\n".len() + body.len();
    let mut search = Brackets::default();
    let mut find = |t: &mut Test| {
        for step in 1.. {
            if let Some(pair) = search.find(&mut t.app, v, close, Duration::from_micros(200)) {
                return (pair, step);
            }
            // Parsing goes on between frames.
            t.app.run_tasks();
        }
        unreachable!()
    };
    let (pair, steps) = find(&mut t);
    assert_eq!(pair, Some(("fn a() ".len(), close)));
    assert!(steps > 1, "the search was over at once");
    assert_eq!(find(&mut t), (pair, 1), "what is known is found at once");
    // Without strings and comments all brackets count.
    t.app.set_syntax(v, "Packages/Text/Plain text.tmLanguage");
    let plain = pair_at(&mut t.app, v, close);
    assert_ne!(plain, pair);
    assert_eq!(find(&mut t).0, plain);
}

#[test]
fn other_applications_get_and_replace_the_selection() {
    let mut t = Test::new("share");
    let v = t.open("", "«ab» c «de»\n");
    let w = t.w;
    assert_eq!(t.app.shared_selection(w).as_deref(), Some("ab\nde"));
    t.app.run("paste_text", &remex_config::map! { "text" => "AB\nDE" }.into());
    t.expect("AB| c DE|\n");
    assert_eq!(t.app.shared_selection(w), None);
    t.app.run("undo", &remex_config::Value::Null);
    t.expect("«ab» c «de»\n");
    assert!(t.app.can_replace_selection(w));
    t.app.buffer_mut(v).read_only = true;
    assert!(!t.app.can_replace_selection(w) && t.app.can_share_selection(w));
    let v = t.open("", &format!("«{}»", "x".repeat((16 << 20) + 1)));
    assert!(!t.app.can_share_selection(w));
    t.app.select(v, vec![remex_editor::Region::new(0, 16 << 20)]);
    assert!(t.app.can_share_selection(w));
}

#[test]
fn misspelled_words_are_found() {
    let mut t = Test::new("spelling");
    let line = |t: &mut Test, v, n: usize| {
        let mut found = vec![];
        t.until(|app| {
            found = spell::in_lines(app, v, n..n + 1);
            !found.is_empty()
        });
        found.iter().map(|r| t.app.buffer(v).rope.text(r.clone())).collect::<Vec<_>>()
    };
    let v = t.open("Plain Text", "|a wordzz, my_zzname and wzzrd.\nfine\nlastzz here");
    assert!(!spell::is_on(&t.app, v));
    t.keys("f6");
    assert!(spell::is_on(&t.app, v));
    assert_eq!(line(&mut t, v, 0), ["wordzz", "wzzrd"]);
    // Around the text and back.
    let selected = |t: &mut Test, keys: &str, want: &str| {
        t.keys(keys);
        let v = t.app.focused_view().unwrap();
        let is_there = t.until(|app| app.buffer(v).rope.text(app.view(v).selection.first().range()) == want);
        assert!(is_there, "{keys}: {want}");
    };
    for want in ["wordzz", "wzzrd", "lastzz", "wordzz"] {
        selected(&mut t, "ctrl+f6", want);
    }
    selected(&mut t, "ctrl+shift+f6", "lastzz");
    selected(&mut t, "ctrl+f6", "wordzz");
    assert_eq!(spell::suggestions(&t.app, v, "wordzz"), ["wordz"]);
    t.run("correct_word", r#"{"word": "word"}"#);
    assert!(t.app.text(v).starts_with("a word, my"));
    t.run("undo", "");
    assert!(t.app.text(v).starts_with("a wordzz, my"));
    // Words that the user adds are fine, also in other places.
    t.run("add_word", r#"{"word": "wordzz"}"#);
    t.run("ignore_word", r#"{"word": "Lastzz"}"#);
    assert_eq!(line(&mut t, v, 0), ["wzzrd"]);
    assert!(spell::in_lines(&mut t.app, v, 2..3).is_empty());
    // A word that is typed is not wrong yet.
    t.run("move_to", r#"{"to": "eof"}"#);
    t.type_(" xzz");
    for _ in 0..20 {
        assert!(spell::in_lines(&mut t.app, v, 2..3).is_empty());
        t.app.wait(std::time::Duration::from_millis(5));
        t.settle();
    }
    t.type_(" ");
    assert_eq!(line(&mut t, v, 2), ["xzz"]);
    // In code only comments and strings are text.
    let v = t.open("Python", "|import zzos\n# see zzcomment\nzzname = \"a zzstring\\n\"\n");
    t.keys("f6");
    assert_eq!(line(&mut t, v, 1), ["zzcomment"]);
    assert_eq!(line(&mut t, v, 2), ["zzstring"]);
    assert!(spell::in_lines(&mut t.app, v, 0..1).is_empty());
}

#[test]
fn indenting() {
    let mut t = Test::new("shift");
    let v = t.open("", "|\t\tabc");
    for (before, command, after) in [
        ("|\t\tabc", "unindent", "|\tabc"),
        ("\t|\t  abc", "unindent", "|\t  abc"),
        ("  |    abc", "unindent", "|  abc"),
        ("|  abc", "indent", "\t|  abc"),
        ("«abc»", "indent", "«\tabc»"),
        ("«\tabc»", "unindent", "«abc»"),
        ("«fizz» bu|zz", "upper_case", "«FIZZ» BU|ZZ"),
    ] {
        t.set(v, before);
        t.run(command, "");
        t.expect(after);
    }
}

#[test]
fn tab_indents_empty_lines() {
    let mut t = Test::new("tab-empty");
    let v = t.open("", "a\n|\nb\n");
    t.keys("tab");
    t.expect("a\n\t|\nb\n");
    for (before, args, after) in [
        ("|\na\n|\n", "", "\t|\na\n\t|\n"),
        ("a\nb|c\n", r#"{"single_line": true}"#, "a\n\tb|c\n"),
        ("a\n|\nb\n", r#"{"force_indent": false}"#, "a\n|\nb\n"),
        ("a\n«\t\tbc\nd»\n", "", "a\n«bc\nd»\n"),
        ("\ta\n|\n", "", "\ta\n\t|\n"),
    ] {
        t.set(v, before);
        t.run("reindent", args);
        t.expect(after);
    }
}

#[test]
fn inserted_tabs_become_spaces_if_asked() {
    let mut t = Test::new("insert-tabs");
    let v = t.open("", "a|b\n");
    t.run("insert", r#"{"characters": "\tq"}"#);
    t.expect("a\tq|b\n");
    t.set(v, "a|b\n");
    t.run("toggle_setting", r#"{"setting": "translate_tabs_to_spaces"}"#);
    t.run("insert", r#"{"characters": "\tq"}"#);
    t.expect("a   q|b\n");
}

/// The numbers are from Sublime Text: where each caret of the line goes.
#[test]
fn words() {
    let mut t = Test::new("words");
    let text = "ab cd, (ef) --gh  fooBar.x_y";
    let v = t.open("", text);
    let mut from = |by: &str, forward: bool, at: &[usize]| -> Vec<usize> {
        let args = format!(r#"{{"by": "{by}", "forward": {forward}}}"#);
        let mut go = |at: &usize| {
            t.app.select(v, vec![remex_editor::Region::caret(*at)]);
            t.run("move", &args);
            t.app.view(v).selection.first().b
        };
        at.iter().map(&mut go).collect()
    };
    assert_eq!(from("words", true, &[0, 3, 7, 8, 12, 18, 25]), [3, 7, 8, 12, 14, 25, 28]);
    assert_eq!(from("words", false, &[7, 12, 14, 25]), [3, 8, 12, 18]);
    assert_eq!(from("word_ends", true, &[3, 6, 11, 16, 24]), [5, 10, 16, 24, 28]);
    assert_eq!(from("word_ends", false, &[10, 16, 24]), [6, 11, 16]);
    assert_eq!(from("subwords", true, &[3, 18, 21, 25]), [5, 21, 24, 27]);
    assert_eq!(from("subword_ends", true, &[18, 21, 24]), [21, 24, 25]);
    for (before, args, after) in [
        ("a  |  b", r#"{"forward": true}"#, "a  |b"),
        ("a    |b", r#"{"forward": false}"#, "a|b"),
        ("a| b", r#"{"forward": true}"#, "a|"),
        ("a| \nb", r#"{"forward": true}"#, "a|b"),
    ] {
        t.set(v, before);
        t.run("delete_word", args);
        t.expect(after);
    }
    for (before, after) in [("ab, |(c)", "ab,« (»c)"), ("a|b", "«ab»"), ("ab«c d»e", "«abc de»")] {
        t.set(v, before);
        t.run("expand_selection", r#"{"to": "word"}"#);
        t.expect(after);
    }
}

#[test]
fn wrapping_keeps_lists_and_code_apart() {
    let mut t = Test::new("wrapping");
    let v = t.open("Python", "x = 1\n\n    # aaa| bbb\n    # ccc ddd\n    f()\n");
    t.run("wrap_lines", r#"{"width": 80}"#);
    t.expect("x = 1\n\n    # aaa| bbb ccc ddd\n    f()\n");
    t.run("wrap_lines", r#"{"width": 14}"#);
    t.expect("x = 1\n\n    # aaa| bbb\n    # ccc ddd\n    f()\n");
    t.set(v, "  - one two three| four\n    five\n* six\n");
    t.run("wrap_lines", r#"{"width": 14}"#);
    t.expect("  - one two\n    three| four\n    five\n* six\n");
}

#[test]
fn searches_find_the_last_empty_line() {
    use remex_editor::find::{FindFlags, Finder};
    let find = |pattern: &str, text: &str| {
        let f = Finder::new(pattern, FindFlags { regex: true, ..Default::default() }).unwrap();
        let rope = remex_text::Rope::from(text);
        f.all(&rope, 0..rope.len(), 100).into_iter().map(|r| (r.start, r.end)).collect::<Vec<_>>()
    };
    assert_eq!(find("^$", "fizz\n\nbuzz\n"), [(5, 5), (11, 11)]);
    assert_eq!(find("^", "a\n"), [(0, 0), (2, 2)]);
    assert_eq!(find("a?$", "a\n"), [(0, 1), (2, 2)]);
    assert_eq!(find("$", "a"), [(1, 1)]);
}

#[test]
fn line_commands_at_edges() {
    let mut t = Test::new("lines-like");
    let v = t.open("JavaScript", "|");
    let cases = [
        // No blank next to brackets.
        ("join_lines", "", "f(|\n  a\n)\n", "f(|a\n)\n"),
        ("join_lines", "", "«a\n\n\nb» \nc\n", "«a b» \nc\n"),
        ("transpose", "", "ab|\ncd\n", "a\nb|cd\n"),
        ("transpose", "", "|ab\n", "a|b\n"),
        ("duplicate_line", "", "a|b|\n", "ab\na|b\nab|\n"),
        ("sort_lines", "", "\nc|\na\n\n", "\n«a\nc»\n\n"),
        ("sort_lines", "", "«c\n»b\na\n", "«b\nc»\na\n"),
        ("permute_selection", r#"{"operation": "reverse"}"#, "«a» «bc»\n", "«bc» «a»\n"),
        ("split_selection_into_lines", "", "«ab c.d» e\n", "«ab» «c».«d» e\n"),
        ("split_selection_into_lines", "", "«ab c\nd» e\n", "«ab c»\n«d» e\n"),
        ("expand_selection_to_paragraph", "", "// a|\n//b\nc\n", "«// a\n//b\n»c\n"),
        ("expand_selection_to_paragraph", "", "\na|\nb\n\nc\n", "\n«a\nb\n»\nc\n"),
        ("wrap_block", r#"{"begin": "{", "end": "}"}"#, "if «a»\n  b\nc\n", "if {|\n  b\n}\nc\n"),
        ("wrap_block", r#"{"begin": "{", "end": "}"}"#, "a |b\nc\n", "a {|b\n}\nc\n"),
        ("toggle_comment", r#"{"block": true}"#, "a |b;\n", "a /*|*/b;\n"),
        ("toggle_comment", r#"{"block": true}"#, "a /*| b */ c;\n", "a | b  c;\n"),
        ("toggle_comment", r#"{"block": true}"#, "// |a\n", "|a\n"),
        ("toggle_comment", "", "a; /* |b */\n", "a;  |b \n"),
        ("expand_selection", r#"{"to": "line_strict"}"#, "«a\n»b\n", "«a\n»b\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "f(a(b)|)\n", "f(a(«b»))\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "((a)|(b))\n", "((a)(«b»))\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "(a|]b)\n", "(a|]b)\n"),
        ("move_to", r#"{"to": "brackets"}"#, "((a)(b)|)\n", "((a)|(b))\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "(a, «[b», c])\n", "(a, [«b, c»])\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "(a, [«b, c])»\n", "(«a, [b, c]»)\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "(a, «[b, c]»)\n", "«(a, [b, c])»\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "((a) «(b)»)\n", "(«(a) (b)»)\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "x «(a)»\n", "«x (a)»\n"),
        ("expand_selection", r#"{"to": "brackets"}"#, "(«a, [b», c])\n", "(«a, [b, c]»)\n"),
        ("expand_selection", r#"{"to": "indentation"}"#, "a |b\n  c\n", "a |b\n  c\n"),
        ("expand_selection", r#"{"to": "something"}"#, "a |b\n", "a |b\n"),
        ("find_under_expand", "", "«foo» Foo fo\n", "«foo» «Foo» fo\n"),
        ("find_under_expand_skip", "", "f|oo a foo\n", "foo a «foo»\n"),
        ("find_under_expand_skip", "", "«a» «b» c\n", "«a» b c\n"),
        ("find_under", "", "foo| food foo\n", "foo food «foo»\n"),
        ("find_all_under", "", "|foo food foo\n", "«foo» food «foo»\n"),
        // A caret at the end goes along with what is added there.
        ("append", r#"{"characters": "x"}"#, "ab|", "abx|"),
        ("append", r#"{"characters": "x", "force": true}"#, "a|b", "a|bx"),
        ("append", r#"{"characters": "x", "force": true}"#, "|", "|x"),
    ];
    for (command, args, before, after) in cases {
        t.set(v, before);
        t.run(command, args);
        assert_eq!(t.shown(), after, "{command} {args} {before:?}");
    }
}

#[test]
fn lines_are_indented_by_the_rules_of_their_language() {
    let mut t = Test::new("indent-rules");
    for (syntax, before, after) in [
        // What is there stays as it is.
        ("Plain Text", "  \tx|", "  \tx\n  \t|"),
        ("Plain Text", "  a|  b", "  a\n  |  b"),
        ("Plain Text", "a {|", "a {\n|"),
        ("C++", "\tif (a)|", "\tif (a)\n\t\t|"),
        ("C++", "\tif (a)\n\t\tb;|", "\tif (a)\n\t\tb;\n\t|"),
        ("C++", "\tf(a,\n\t\t(b));|", "\tf(a,\n\t\t(b));\n\t|"),
        ("C++", "\tf(a,|", "\tf(a,\n\t\t|"),
        ("C++", "\ta;\n\t\t// b {|", "\ta;\n\t\t// b {\n\t|"),
        ("C++", "/*\n   * a {|", "/*\n   * a {\n   |"),
        ("Python", "if a: # b|", "if a: # b\n\t|"),
        ("YAML", "a:|", "a:\n  |"),
    ] {
        t.open(syntax, before);
        t.run("insert", r#"{"characters": "\n"}"#);
        t.expect(after);
    }
    t.open("C++", "\tif (a) {|}");
    t.run("insert", r#"{"characters": "\nb;\nc;\n"}"#);
    t.expect("\tif (a) {\n\t\tb;\n\t\tc;\n\t|}");
    let v = t.open("C++", "«if (a &&\nb)\nc;\nd;\n/*\n  e\n*/\nx = {\n1\n};»\n");
    t.run("reindent", "");
    assert_eq!(t.app.text(v), "if (a &&\n\tb)\n\tc;\nd;\n/*\n  e\n*/\nx = {\n\t1\n};\n");
    t.open("C++", "\ta|b\n");
    t.keys("primary+shift+enter");
    t.expect("|\n\tab\n");
}

#[test]
fn history_tells_of_all_commands() {
    let mut t = Test::new("history");
    let v = t.open("", "|");
    for c in ["a", "b", " ", "c"] {
        t.type_(c);
    }
    t.run("move", r#"{"by": "characters", "forward": false}"#);
    let named =
        |i, all| t.app.buffer(v).history(i, all).map(|h| (h.0, h.1.str("characters").map(str::to_owned)));
    assert_eq!(named(0, true).unwrap().0, "move");
    assert_eq!(named(-1, true), Some(("insert".into(), Some(" c".into()))));
    assert_eq!(named(0, false), named(-1, true));
    assert_eq!(named(-1, false), Some(("insert".into(), Some("ab".into()))));
}

#[test]
fn clusters_of_indian_scripts() {
    use remex_editor::layout::cluster_len;
    for (text, first) in [("नि", "नि"), ("क्षा", "क्षा"), ("कम", "क"), ("কা", "কা"), ("த்", "த்"), ("ab", "a")]
    {
        assert_eq!(&text[..cluster_len(text)], first);
    }
}

#[test]
fn slashes_above_digits() {
    use remex_editor::context::KeyPress;
    use remex_editor::keymap::{Key, mods};
    let mut t = Test::new("slashes");
    let v = t.open("Python", "a|");
    let control = if cfg!(target_os = "macos") { mods::SUPER } else { mods::CTRL };
    // On a German keyboard.
    let press = KeyPress { key: Key::new(control | mods::SHIFT, "7"), text: "/".into(), digit: None };
    t.app.key_press(t.w, &press);
    assert_eq!(t.app.text(v), "# a");
}
