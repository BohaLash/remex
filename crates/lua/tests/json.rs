//! The package `Remex JSON`, in an editor without a screen.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::Value;
use remex_editor::{Region, ViewId};
use std::path::Path;

fn start(name: &str) -> Test {
    let mut t = Test::new(name);
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/native/Remex JSON");
    std::os::unix::fs::symlink(package.canonicalize().unwrap(), t.home.join("Packages/Remex JSON")).unwrap();
    t.app.reload_packages();
    remex_lua::install(&mut t.app);
    t.settle();
    t
}

fn message(t: &Test) -> String {
    t.app.window(t.w).unwrap().message.clone().map_or(String::new(), |m| m.0)
}

/// Waits until there is no bar any more.
#[track_caller]
fn done(t: &mut Test, v: ViewId) {
    let begin = std::time::Instant::now();
    while t.app.view(v).status.contains_key("json") {
        assert!(begin.elapsed().as_secs() < 60, "{:?}", t.app.view(v).status);
        t.app.run_tasks();
        t.app.wait(std::time::Duration::from_millis(1));
    }
    assert!(!t.app.console.iter().any(|l| l.contains(".lua")), "{:#?}", t.app.console);
}

/// Runs a command on a marked text, compares, and checks that undo is one step.
#[track_caller]
fn check(t: &mut Test, before: &str, command: &str, after: &str) {
    let v = t.open("JSON", before);
    let shown = t.shown();
    t.run(command, "");
    done(t, v);
    assert_eq!(t.shown(), after, "{}", message(t));
    if t.app.text(v) != before.replace('|', "") {
        t.run("undo", "");
        assert_eq!(t.shown(), shown);
        t.run("redo", "");
        assert_eq!(t.shown(), after);
        // What was formatted stays as it is.
        t.run(command, "");
        done(t, v);
        assert_eq!(t.shown(), after);
        assert!(message(t).contains("nothing to change"), "{}", message(t));
    }
}

#[test]
fn formats() {
    let mut t = start("json-format");
    let mut format = |a: &str, b: &str| check(&mut t, a, "json_format", b);
    format(
        "{\"a\":[1,{},[ ]],\"b\" :null}|",
        "{\n\t\"a\": [\n\t\t1,\n\t\t{},\n\t\t[]\n\t],\n\t\"b\": null\n}|",
    );
    // A line break at the end stays, and is not added.
    format("|[]\n\n\n", "|[]\n");
    format(" | \"x\" ", "|\"x\"");
    // Numbers, escapes and names that come twice stay as they are.
    format(
        r#"|[1.0,-0,1E+400,12345678901234567890,"\u00e9\/\\","\\\"",{"a":1,"a":2}]"#,
        "|[\n\t1.0,\n\t-0,\n\t1E+400,\n\t12345678901234567890,\n\t\"\\u00e9\\/\\\\\",\n\t\"\\\\\\\"\",\n\t{\n\t\t\"a\": 1,\n\t\t\"a\": 2\n\t}\n]",
    );
    // Brackets, commas and blanks in quotes are text.
    format("|[\"a, [b]  {c: d}//\"]", "|[\n\t\"a, [b]  {c: d}//\"\n]");
    // The cursor stays at its token.
    format("{\"é\":[1,|22,3]}", "{\n\t\"é\": [\n\t\t1,\n\t\t|22,\n\t\t3\n\t]\n}");
    format("{\"é\":[1,2|2,3]}", "{\n\t\"é\": [\n\t\t1,\n\t\t2|2,\n\t\t3\n\t]\n}");
    format("[1,2   |   ]", "[\n\t1,\n\t2|\n]");
    // One value in each line, as in a log.
    format("|{\"a\":1}\n{\"a\":2}\n", "|{\n\t\"a\": 1\n}\n{\n\t\"a\": 2\n}\n");
}

#[test]
fn uses_the_indentation_of_the_file() {
    let mut t = start("json-indent");
    let v = t.open("JSON", "[[1]]");
    let settings = &mut t.app.view_mut(v).settings;
    settings.set("translate_tabs_to_spaces", Value::Bool(true));
    settings.set("tab_size", Value::Int(2));
    t.keys("primary+k primary+f");
    assert_eq!(t.app.text(v), "[\n  [\n    1\n  ]\n]");
}

#[test]
fn minifies() {
    let mut t = start("json-minify");
    let mut minify = |a: &str, b: &str| check(&mut t, a, "json_minify", b);
    minify("{\n\t\"a b\": [ 1, |2 ],\n\t\"c\": { }\n}\n", "{\"a b\":[1,|2],\"c\":{}}\n");
    minify("|[1]\n\n[\n2]", "|[1]\n[2]");
    minify("|[1, // one\n2 /* two */ ]", "|[1,// one\n2/* two */]");
}

#[test]
fn comments_and_last_commas_stay() {
    let mut t = start("json-comments");
    let mut format = |a: &str, b: &str| check(&mut t, a, "json_format", b);
    format(
        "|// top\n/* more */\n{ // in\n\"a\":1, // one\n// two\n\"b\":[1,],/* c */\"d\":2 // end\n}\n// bottom",
        "|// top\n/* more */\n{ // in\n\t\"a\": 1, // one\n\t// two\n\t\"b\": [\n\t\t1,\n\t], /* c */ \"d\": 2 // end\n}\n// bottom",
    );
    format("|[// only\n]", "|[ // only\n]");
    format("|[1 // one\n,2]", "|[\n\t1 // one\n\t,\n\t2\n]");
}

#[test]
fn formats_what_is_selected() {
    let mut t = start("json-selected");
    let v = t.open("", "log:\n    got «{\"é\":[1]}» at 12:30\n");
    t.run("json_format", "");
    t.expect("log:\n    got «{\n    \t\"é\": [\n    \t\t1\n    \t]\n    }» at 12:30\n");
    t.run("json_minify", "");
    t.expect("log:\n    got «{\"é\":[1]}» at 12:30\n");
    assert!(!t.app.view(v).status.contains_key("json"));
}

#[test]
fn mistakes_change_nothing() {
    let mut t = start("json-mistakes");
    for (text, says) in [
        ("[1,\n|,2]", "line 2: a value or “]” is expected here"),
        ("{\"a\" |1}", "“:” is expected here"),
        ("{\"a\":|}", "a value is expected here"),
        ("{\"a\":1 |\"b\":2}", "“,” or “}” is expected here"),
        ("{|a:1}", "a name in quotes or “}” is expected here"),
        ("[1|}", "“,” or “]” is expected here"),
        ("[1]|]", "a value is expected here"),
        ("[1|", "“,” or “]” is expected here"),
        ("|", "a value is expected here"),
        ("[|tru]", "this is no value"),
        ("[|01]", "this is no value"),
        ("[|1.]", "this is no value"),
        ("[1,|.5]", "this is no value"),
        ("[|'a']", "a value or “]” is expected here"),
        ("[\"é\",\n|\"abc]", "line 2: this quote is never closed"),
        ("{\n\"a\": |\"b,\n\"c\": 1\n}", "line 2: this quote is never closed"),
        ("[1] |/* a", "this comment is never closed"),
    ] {
        let v = t.open("JSON", &text.replace('|', ""));
        let count = t.app.buffer(v).change_count;
        for command in ["json_format", "json_minify"] {
            t.app.select(v, vec![Region::caret(0)]);
            t.run(command, "");
            assert!(message(&t).ends_with(says), "{text}: {}", message(&t));
            t.expect(text);
        }
        assert_eq!(t.app.buffer(v).change_count, count);
    }
    let v = t.open("JSON", &"[".repeat(100_000));
    t.run("json_format", "");
    done(&mut t, v);
    assert!(message(&t).contains("nested too deeply"), "{}", message(&t));
}

/// Random JSON as it should be formatted, in one line, and with random blanks.
fn random(next: &mut dyn FnMut(usize) -> usize, depth: usize, level: usize, out: &mut [String; 3]) {
    const VALUES: [&str; 12] = [
        "1",
        "-2.5",
        "0",
        "10e-3",
        "true",
        "false",
        "null",
        r#""""#,
        r#""a\"b\\""#,
        r#""{[,:]}""#,
        r#""żółw 🐢""#,
        r#""\\""#,
    ];
    const BLANKS: [&str; 6] = ["", "", " ", "\n", "\t \n", "    "];
    let kind = next(if depth == 0 { 1 } else { 3 });
    if kind == 0 {
        let value = match next(40) {
            0 => format!("\"{}\"", "long ü ".repeat(next(9000))),
            _ => VALUES[next(VALUES.len())].to_owned(),
        };
        return out.iter_mut().for_each(|o| *o += &value);
    }
    let (open, close) = if kind == 1 { ("[", "]") } else { ("{", "}") };
    out.iter_mut().for_each(|o| *o += open);
    let n = next(5);
    for i in 0..n {
        out[0] += &format!("\n{}", "\t".repeat(level + 1));
        out[2] += BLANKS[next(6)];
        if kind == 2 {
            let name = ["\"\"", "\"a\"", "\"\\\"é\""][next(3)];
            out[0] += &format!("{name}: ");
            out[1] += &format!("{name}:");
            out[2] += &format!("{name}{}:{}", BLANKS[next(6)], BLANKS[next(6)]);
        }
        random(next, depth - 1, level + 1, out);
        out[2] += BLANKS[next(6)];
        if i + 1 < n {
            out.iter_mut().for_each(|o| *o += ",");
        }
    }
    if n > 0 {
        out[0] += &format!("\n{}", "\t".repeat(level));
    }
    out[2] += BLANKS[next(6)];
    out.iter_mut().for_each(|o| *o += close);
}

#[test]
fn random_texts() {
    let mut t = start("json-random");
    let mut seed = 7u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut large = 0;
    for _ in 0..150 {
        let mut texts = [const { String::new() }; 3];
        random(&mut next, 7, 0, &mut texts);
        large += usize::from(texts[2].len() > 50_000);
        let v = t.open("JSON", "");
        t.app.set_text(v, &texts[2]);
        for (command, i) in [("json_format", 0), ("json_minify", 1), ("json_format", 0)] {
            t.run(command, "");
            done(&mut t, v);
            assert!(t.app.text(v) == texts[i], "{command}: {}\n{}", message(&t), texts[2]);
        }
    }
    assert!(large > 5, "only {large} of them were read in several pieces");
}

/// Wherever the text is cut while it is read, the result is the same.
#[test]
fn pieces_of_any_size() {
    let mut t = start("json-pieces");
    let code = r##"
        local format = require "Remex JSON.lib.format"
        local text = '// a\r\n{ "a\\\\\\"b" : [ -1.5e3 , true, { } ] /* c */ , // d\n"e\\\\":"",} // f\n [12]\n'
        local function run(size, indent)
          local at, out, old = 1, "", ""
          local problem = format(function()
            at = at + size
            return text:sub(at - size, at - 1)
          end, function(new, before) out, old = out .. new, old .. before end, "\n", indent)
          assert(not problem, problem)
          assert(old == text)
          return out
        end
        for _, indent in ipairs { "  ", false } do
          local whole = run(#text, indent or nil)
          for size = 1, #text do assert(run(size, indent or nil) == whole, size) end
          remex.log(whole)
        end
    "##;
    t.file("Packages/Tool/tool.lua", code);
    t.app.reload_packages();
    t.app.emit(remex_editor::plugin::Event::PackagesChanged);
    t.settle();
    let log = t.app.console.join("\n");
    let pretty = "// a\n{\n  \"a\\\\\\\"b\": [\n    -1.5e3,\n    true,\n    {}\n  ] /* c */, // d\n  \"e\\\\\": \"\",\n} // f\n[\n  12\n]\n";
    assert!(log.contains(pretty), "{log}");
    assert!(
        log.contains("// a\n{\"a\\\\\\\"b\":[-1.5e3,true,{}]/* c */,// d\n\"e\\\\\":\"\",}// f\n[12]\n"),
        "{log}"
    );
}

fn many(n: usize) -> String {
    let rows: Vec<_> =
        (0..n).map(|i| format!(r#"{{"id":{i},"name":"żółw {i}","tags":["a","b"]}}"#)).collect();
    format!("[{}]\n", rows.join(","))
}

#[test]
fn large_files_are_done_in_slices() {
    let mut t = start("json-large");
    let text = many(150_000);
    let v = t.open("JSON", "");
    t.run("json_format", "");
    t.app.set_text(v, &text);
    t.app.select(v, vec![Region::caret(0)]);
    t.run("json_format", "");
    // Only a part is done, and none of it can be seen.
    let bar = &t.app.view(v).status["json"];
    assert!(bar.starts_with("Formatting ") && bar.ends_with('%'), "{bar}");
    assert_eq!(bar.chars().filter(|c| "█░".contains(*c)).count(), 20, "{bar}");
    assert!(t.app.text(v) == text);
    assert_eq!(message(&t), "", "this would hide the bar");
    // Typing goes on, and stops it.
    t.app.run_tasks();
    t.type_(" ");
    done(&mut t, v);
    assert!(message(&t).contains("stopped"), "{}", message(&t));
    assert!(t.app.text(v) == format!(" {text}"));
    t.run("undo", "");
    // Another command takes its place.
    t.run("json_minify", "");
    t.run("json_format", "");
    // Moving the cursor does not stop it.
    t.app.run_tasks();
    let at = text.find("\"id\":70000,").unwrap();
    t.app.select(v, vec![Region::caret(at)]);
    let (mut last, mut seen) = (0, 0);
    while let Some(bar) = t.app.view(v).status.get("json").cloned() {
        let part: usize = bar.trim_end_matches('%').rsplit(' ').next().unwrap().parse().unwrap();
        assert!(bar.starts_with("Formatting") && part >= last && part <= 100, "{bar} after {last} %");
        seen += usize::from(part > last);
        last = part;
        t.app.run_tasks();
        t.app.wait(std::time::Duration::from_millis(1));
    }
    assert!(seen > 10, "{seen}");
    let formatted = t.app.text(v);
    let caret = t.app.view(v).selection[0].b;
    assert!(formatted[caret..].starts_with("\"id\": 70000,"), "{}", &formatted[caret..caret + 20]);
    assert!(
        formatted.starts_with(
            "[\n\t{\n\t\t\"id\": 0,\n\t\t\"name\": \"żółw 0\",\n\t\t\"tags\": [\n\t\t\t\"a\",\n"
        )
    );
    // More than is replaced at once, and still one step.
    assert!(formatted.len() > 10_000_000 && formatted.ends_with("\t}\n]\n"));
    t.run("undo", "");
    assert!(t.app.text(v) == text);
    t.run("redo", "");
    assert!(t.app.text(v) == formatted);
    t.run("json_minify", "");
    done(&mut t, v);
    assert!(t.app.text(v) == text);
}

#[test]
fn files_on_the_disk() {
    let mut t = start("json-disk");
    t.file("Packages/User/Preferences.sublime-settings", r#"{"huge_file_size": 1048576}"#);
    t.app.reload_packages();
    let mut open = |name: &str, bytes: &[u8]| {
        let path = t.home.join(name);
        std::fs::write(&path, bytes).unwrap();
        let v = t.app.open_file(t.w, &path, Default::default()).unwrap();
        assert!(t.app.buffer(v).huge.is_some());
        assert!(t.until(|a| a.rope(v).is_indexed()));
        t.run("json_format", "");
        done(&mut t, v);
        (t.app.rope(v).bytes(0..usize::MAX), message(&t))
    };
    // Their line breaks are part of the text.
    let text = many(40_000);
    let (new, _) = open("windows.json", text.replace("},{", "},\r\n{").as_bytes());
    assert!(new.starts_with(b"[\r\n\t{\r\n\t\t\"id\": 0,\r\n"));
    assert_eq!(new.iter().filter(|b| **b == b'\n').count(), new.windows(2).filter(|w| w == b"\r\n").count());
    // What is no text would be lost.
    let mut bytes = text.replace("39999\"", "39999?\"").into_bytes();
    let at = bytes.iter().rposition(|b| *b == b'?').unwrap();
    bytes[at] = 0xFF;
    let (new, says) = open("damaged.json", &bytes);
    assert!(new == bytes && says.contains("cannot be read"), "{says}");
}
