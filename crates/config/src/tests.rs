use crate::*;

#[test]
fn json_dialect() {
    let v = json::parse("// top\n{ \"a\": [1, 2.5, -3e2,], /* c */ \"b\": {\"x\": null,}, \"re\": \"\\w+\\t\\u00e9\\ud83e\\udd80\" }").unwrap();
    assert_eq!(v.get("a").unwrap().items().len(), 3);
    assert_eq!(v.str("re"), Some("\\w+\té🦀"));
    assert_eq!(json::parse(&json::to_string_pretty(&v)).unwrap(), v);
    assert_eq!(json::parse(&json::to_string(&v)).unwrap(), v);
    assert_eq!(json::parse("  // nothing\n").unwrap(), Value::Null);
    let e = json::parse("{\n  \"a\": 1\n  \"b\": 2\n}").unwrap_err();
    assert_eq!((e.line, e.column), (3, 3));
    for bad in ["[1", "{\"a\"}", "{a: 1}", "[1] 2", "\"x", "tru", "/* x"] {
        assert!(json::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn json_edits_keep_comments() {
    let src = "// mine\n{\n\t\"a\": 1, // one\n\t\"b\": [1, 2]\n}\n";
    let s = json::set_key(src, "a", Some(&Value::Int(5))).unwrap();
    assert_eq!(s, src.replace(": 1,", ": 5,"));
    let s = json::set_key(src, "c", Some(&"x".into())).unwrap();
    assert_eq!(s, "// mine\n{\n\t\"a\": 1, // one\n\t\"b\": [1, 2],\n\t\"c\": \"x\"\n}\n");
    let s = json::set_key("{\n\t\"a\": 1,\n\t\"b\": 2,\n}\n", "a", None).unwrap();
    assert_eq!(s, "{\n\t\"b\": 2,\n}\n");
    assert_eq!(json::set_key("", "k", Some(&true.into())).unwrap(), "{\n\t\"k\": true\n}\n");
    let s = json::set_key("{}", "k", Some(&true.into())).unwrap();
    assert_eq!(json::parse(&s).unwrap().bool("k"), Some(true));
}

#[test]
fn yaml_structures() {
    let y = yaml::parse(
        r#"%YAML 1.2
---
# comment
name: Test  # trailing
version: 2
exts: [a, 'b c', "d\te"]
single: 'it''s #1: x'
url: http://x.y/z#frag
contexts:
  main:
    - match: \b(if|else)\b
      scope: keyword.control
      push:
        - meta_scope: a.b
        - match: ''
          pop: true
    - include: other
  seq_same_indent:
  - a
  - - nested
    - x: 1
      y: {p: q, r: [1, 2]}
literal: |
  line one
    indented

  last
folded: >-
  a
  b

  c
regex: |-
  (?x:
    a # c
  )
plain: one
  two
empty:
num: 007
"#,
    )
    .unwrap();
    assert_eq!(y.str("name"), Some("Test"));
    assert_eq!(y.get("version"), Some(&Value::Int(2)));
    assert_eq!(y.get("exts").unwrap().items()[2].as_str(), Some("d\te"));
    assert_eq!(y.str("single"), Some("it's #1: x"));
    assert_eq!(y.str("url"), Some("http://x.y/z#frag"));
    let main = y.get("contexts").unwrap().get("main").unwrap().items();
    assert_eq!(main[0].str("match"), Some("\\b(if|else)\\b"));
    assert_eq!(main[0].get("push").unwrap().items()[1].bool("pop"), Some(true));
    let seq = y.get("contexts").unwrap().get("seq_same_indent").unwrap().items();
    assert_eq!(seq[1].items()[1].get("y").unwrap().get("r").unwrap().items().len(), 2);
    assert_eq!(y.str("literal"), Some("line one\n  indented\n\nlast\n"));
    assert_eq!(y.str("folded"), Some("a b\nc"));
    assert_eq!(y.str("regex"), Some("(?x:\n  a # c\n)"));
    assert_eq!(y.str("plain"), Some("one two"));
    assert_eq!(y.get("empty"), Some(&Value::Null));
    assert_eq!(y.str("num"), Some("007"));
}

#[test]
fn yaml_anchors_and_errors() {
    let y = yaml::parse("base: &b\n  x: 1\n  y: 2\nc:\n  <<: *b\n  y: 3\nd: *b\n").unwrap();
    assert_eq!(y.get("c").unwrap().get("x"), Some(&Value::Int(1)));
    assert_eq!(y.get("c").unwrap().get("y"), Some(&Value::Int(3)));
    assert_eq!(y.get("d"), y.get("base"));
    for bad in ["a: [1", "a: 'x", "a: *nope", "a: 1\n  b: 2\n c: 3"] {
        assert!(yaml::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn plists_and_snippets() {
    let v = plist::parse(
        "<?xml version=\"1.0\"?><!DOCTYPE plist><plist version=\"1.0\"><dict>\n<key>name</key><string>A &amp; B</string>\
         <key>on</key><true/><key>list</key><array><integer>4</integer><dict/></array></dict></plist>",
    )
    .unwrap();
    assert_eq!(v.str("name"), Some("A & B"));
    assert_eq!(v.bool("on"), Some(true));
    assert_eq!(v.get("list").unwrap().items().len(), 2);
    let t =
        xml::tokenize("<snippet><content><![CDATA[a <b> $1]]></content><tabTrigger>x</tabTrigger></snippet>");
    assert_eq!(xml::element_text(&t, "content").unwrap(), "a <b> $1");
    assert_eq!(xml::element_text(&t, "scope"), None);
    let t = xml::tokenize("<a href=\"x>y\" b=1 c>t</a><br/>");
    assert_eq!(
        t[0],
        xml::Token::Open {
            name: "a".into(),
            attrs: vec![("href".into(), "x>y".into()), ("b".into(), "1".into()), ("c".into(), "".into())],
            closed: false
        }
    );
}

#[test]
fn packages_override_each_other() {
    let root = std::env::temp_dir().join(format!("remex-pkgs-{}", std::process::id()));
    let (inst, loose) = (root.join("Installed Packages"), root.join("Packages"));
    std::fs::create_dir_all(&inst).unwrap();
    std::fs::create_dir_all(loose.join("Zeta/sub")).unwrap();
    std::fs::create_dir_all(loose.join("User")).unwrap();
    let file = |n: &str, b: &str| (n.to_owned(), b.as_bytes().to_vec());
    let bundled = zip::write(&[
        file("Alpha/x.json", "{}"),
        file("Default/a.json", "{\"v\": 1}"),
        file("Zeta/a.json", "0"),
    ]);
    std::fs::write(
        inst.join("Zeta.sublime-package"),
        zip::write(&[file("a.json", "2"), file("b.txt", "zipped")]),
    )
    .unwrap();
    std::fs::write(loose.join("Zeta/sub/a.json"), "3").unwrap();
    std::fs::write(loose.join("Zeta/b.txt"), "loose").unwrap();
    std::fs::write(loose.join("User/a.json"), "4").unwrap();
    let z = zip::Zip::from_static(Box::leak(bundled.into_boxed_slice())).map(std::sync::Arc::new);
    let p = Packages::load(z, &inst, &loose, &["Alpha".into()]);
    assert_eq!(p.names().collect::<Vec<_>>(), ["Default", "Zeta", "User"]);
    assert_eq!(
        p.named("a.json"),
        [
            "Packages/Default/a.json",
            "Packages/Zeta/a.json",
            "Packages/Zeta/sub/a.json",
            "Packages/User/a.json"
        ]
    );
    assert_eq!(p.read_text("Packages/Zeta/a.json").unwrap(), "2");
    assert_eq!(p.read_text("Packages/Zeta/b.txt").unwrap(), "loose");
    assert_eq!(p.read_json("Packages/Default/a.json").unwrap().get("v"), Some(&Value::Int(1)));
    assert_eq!(p.third_party().count(), 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn settings_layers() {
    let base = map! { "a" => 1i64, "b" => true };
    let user = map! { "a" => 2i64 };
    let mut s = Settings::new(vec![base.into(), user.into()]);
    assert_eq!((s.int("a", 0), s.bool("b", false), s.int("zz", 9)), (2, true, 9));
    s.set("a", Value::Int(3));
    assert_eq!(s.flatten().get("a"), Some(&Value::Int(3)));
    s.erase("a");
    assert_eq!(s.int("a", 0), 2);
}

#[test]
fn places_in_a_list_count_from_0() {
    let text = "{\n\t\"a\": [1],\n\t// [\n\t\"rules\": [\n\t\t{\"x\": 1, \"y\": \"é\"},\n\t\t{\"x\": 2}, {\"y\": 3},\n\t],\n}";
    let places = crate::json::places_in_list(text, "rules", "y").unwrap();
    assert_eq!(places, [Some((4, 16)), None, Some((5, 18))]);
}

#[test]
fn packs_give_back_their_files() {
    let body = |i: usize| format!("text {i} ").repeat(i * 7).into_bytes();
    let mut files: Vec<(String, Vec<u8>)> =
        (0..300).map(|i| (format!("P{}/f{i}.{}", i % 7, ["a", "b", "c"][i % 3]), body(i))).collect();
    files.push(("Zero/empty.a".into(), vec![]));
    let z = zip::Zip::from_static(zip::pack(&files).leak()).unwrap();
    for (name, body) in &files {
        assert_eq!(z.read(name).as_ref(), Some(body), "{name}");
    }
    assert_eq!(z.names().count(), files.len());
    assert!(z.names().is_sorted());
    assert!(z.read("P0/nothing.a").is_none());
}
