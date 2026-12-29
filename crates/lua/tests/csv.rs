//! The package `Remex CSV`, in an editor without a screen.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_editor::layout::is_wide;
use remex_editor::{Region, ViewId};
use std::path::Path;

const RAINBOW: &str = "CSV (Rainbow)";

fn start(name: &str) -> Test {
    let mut t = Test::new(name);
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/native/Remex CSV");
    std::os::unix::fs::symlink(package.canonicalize().unwrap(), t.home.join("Packages/Remex CSV")).unwrap();
    t.app.reload_packages();
    remex_lua::install(&mut t.app);
    t.settle();
    clean(&t);
    t
}

#[track_caller]
fn clean(t: &Test) {
    assert!(
        !t.app.console.iter().any(|l| l.contains("traceback") || l.contains(".lua")),
        "{:#?}",
        t.app.console
    );
}

fn open(t: &mut Test, text: &str) -> ViewId {
    // Takes out the marks for cursors.
    let marked = t.open(RAINBOW, text);
    let regions = t.app.view(marked).selection.iter().copied().collect();
    let path = t.file(&format!("{}.csv", marked.0), &t.app.text(marked));
    let v = t.app.open_file(t.w, &path, Default::default()).unwrap();
    t.app.view_mut(v).size = (800.0, 600.0);
    t.app.select(v, regions);
    done(t);
    v
}

/// Waits for all that the package does later.
fn done(t: &mut Test) {
    let v = t.app.focused_view().unwrap();
    let mut quiet = 0;
    assert!(t.until(|app| {
        let busy = app.view(v).status.contains_key("csv_job");
        quiet = if busy { 0 } else { quiet + 1 };
        quiet > 4
    }));
    clean(t);
}

fn message(t: &Test) -> String {
    t.app.window(t.w).unwrap().message.clone().map_or(String::new(), |m| m.0)
}

/// Runs a command on a marked text, compares, and checks that undo is one step.
#[track_caller]
fn check(t: &mut Test, before: &str, command: &str, args: &str, after: &str) {
    let v = open(t, before);
    let text = t.app.text(v);
    let selection = t.shown();
    t.run(command, args);
    done(t);
    assert_eq!(t.shown(), after, "{command} {args}: {}", message(t));
    if t.app.text(v) != text {
        t.run("undo", "");
        assert_eq!(t.shown(), selection, "undo of {command} {args}");
        t.run("redo", "");
        assert_eq!(t.shown(), after, "redo of {command} {args}");
    }
    done(t);
}

/// The rows on the screen with their columns, without blanks at the end.
fn screen(t: &Test, v: ViewId) -> Vec<String> {
    let (view, rope) = (t.app.view(v), t.app.rope(v));
    let row = |row| {
        let (line, sub) = view.line_at_row(row);
        let (l, sub) = view.layout(&rope, line, sub);
        let (mut out, mut width) = (String::new(), 0);
        for g in l.row_glyphs(sub) {
            let at = (g.x / 10.0).round() as usize;
            out += &" ".repeat(at.saturating_sub(width));
            let text = rope.text(g.at..g.at + g.len);
            out += if text == "\t" { "→" } else { &text };
            width = at + if text.starts_with(is_wide) { 2 } else { 1 };
        }
        out
    };
    (0..view.row_count()).map(row).collect()
}

#[track_caller]
fn wait_for(t: &mut Test, v: ViewId, rows: &[&str]) {
    for _ in 0..200 {
        if screen(t, v) == rows {
            return;
        }
        t.settle();
    }
    clean(t);
    assert_eq!(screen(t, v), rows);
}

#[test]
fn columns_are_deleted() {
    let mut t = start("csv-delete");
    let mut delete = |a: &str, b: &str| check(&mut t, a, "csv_delete_column", "", b);
    delete("a,b,c\n1,|2,3\n", "a,c\n1,|3\n");
    delete("a,b,c\n|1,2,3\n", "b,c\n|2,3\n");
    // Without a line break at the end, and with one more cell or fewer.
    delete("a,b,c\n1\n1,2\n1,2,3,4\n1,2,3|", "a,b\n1\n1,2\n1,2,4\n1,2|");
    // Several cursors, and a selection over several cells.
    delete("a|,b,c|,d\n1,2,3,4\n1\n", "b|,d|\n2,4\n\n");
    delete("a,b,c,d\n1,«2,3»,4\n1,2\n", "a,d\n1,4|\n1\n");
    // Quotes, line breaks in them, spaces, blank lines and comments stay.
    delete(
        "id, \"na\"\"me\" ,x\n# one, two\n\n1,\"a,\nb\", |c\n 2 ,'q',\"z\"\n",
        "id, \"na\"\"me\" \n# one, two\n\n1,\"a,\nb\"|\n 2 ,'q'\n",
    );
    delete("名,é|é,z\n漢字,ü,🎉\n", "名,z|\n漢字,🎉\n");
    delete("a,b\n1,2\n\u{FEFF},|\n", "a\n1\n\u{FEFF}|\n");
    check(&mut t, "a\n1|\n", "csv_delete_column", "", "a\n1|\n");
    assert!(message(&t).contains("no other column"));
}

#[test]
fn columns_are_added() {
    let mut t = start("csv-add");
    let mut add = |a: &str, after: bool, b: &str| {
        check(&mut t, a, "csv_add_column", &format!(r#"{{"after": {after}}}"#), b)
    };
    add("a,b\n1,2|\n", true, "a,b,\n1,2,|\n");
    add("a,b\n1,2|\n", false, "a,,b\n1,|,2\n");
    add("a,b\n|1,2\n\n3\n\"x\ny\",2", true, "a,,b\n1,|,2\n\n3,\n\"x\ny\",,2");
    add("a,b,c\n1|,2,3|\n", true, "a,,b,c,\n1,|,2,3,|\n");
    add("a,b,c\n1|,2,3|\n", false, ",a,b,,c\n|,1,2,|,3\n");
    add("a,b,c\n1,2,3|\n1\n1,2\n", false, "a,b,,c\n1,2,|,3\n1\n1,2,\n");
}

#[test]
fn columns_are_moved() {
    let mut t = start("csv-move");
    let mut shift = |a: &str, forward: bool, b: &str| {
        check(&mut t, a, "csv_move_column", &format!(r#"{{"forward": {forward}}}"#), b)
    };
    shift("a,b,c\n1,2|2,3\n", true, "a,c,b\n1,3,2|2\n");
    shift("a,b,c\n1,2|2,3\n", false, "b,a,c\n2|2,1,3\n");
    // The end of a row has its line break, and maybe none.
    shift("a,b\n|1,2\n3,\"4\n5\"", true, "b,a\n2,|1\n\"4\n5\",3");
    // A value stays in its column if there is none beside it.
    shift("a,b,c\n1,2|,3\n4,5\n6\n", true, "a,c,b\n1,3,2|\n4,,5\n6\n");
    shift("a,b,c\n1,2|,3\n4,5\n6\n", false, "b,a,c\n2|,1,3\n5,4\n,6\n");
    // Names behind a sign for comments are no comment.
    shift("# a,b|,c\n#1,2,3\n#1,2\n", true, "# a,c,b|\n#1,3,2\n#1,2\n");
    // Beside each other they go together.
    shift("a,b,c,d\n|1,|2,3,4\n", true, "c,a,b,d\n3,|1,|2,4\n");
    shift("a,b,c\n1|,2,3|\n", false, "a,c,b\n1|,3|,2\n");
    shift("a,b\n1,2|\n", true, "a,b\n1,2|\n");
    assert!(message(&t).contains("no column further to the right"));
}

#[test]
fn rows_are_sorted() {
    let mut t = start("csv-sort");
    let mut sort = |a: &str, reverse: bool, b: &str| {
        check(&mut t, a, "csv_sort", &format!(r#"{{"reverse": {reverse}}}"#), b)
    };
    // As numbers, with empty ones at the end and the names at the start.
    let text = "name,n\na,10\nb,|9\nc,\nd,-1.5\ne,9\nf\ng,\"1,000\"\nh,1e1\n";
    sort(text, false, "name,n\nd,-1.5\nb,|9\ne,9\na,10\nh,1e1\ng,\"1,000\"\nc,\nf\n");
    sort(text, true, "name,n\ng,\"1,000\"\na,10\nh,1e1\nb,|9\ne,9\nd,-1.5\nc,\nf\n");
    // Texts in their natural order, after numbers.
    sort(
        "x\nfile10\nFile9\n|é1\n7\nf\nz\nД\nґа\nгя\nд\nEa\n",
        false,
        "x\n7\n|é1\nEa\nf\nFile9\nfile10\nz\nгя\nґа\nД\nд\n",
    );
    // Rows change places, and what is between them stays.
    sort(
        "# top\nk,v\n3,\"c\nc\"\n\n# in, side\n1,a|\n2,b",
        false,
        "# top\nk,v\n1,a|\n\n# in, side\n2,b\n3,\"c\nc\"",
    );
    // Data without names: the first row has a number, or one that comes again.
    sort("2,b|\n1,a\n", false, "1,a\n2,b|\n");
    sort("b|\na\nb\n", false, "a\nb|\nb\n");
    // By several columns, in their order.
    sort("a,b\nx|,2|\ny,1\nx,1\n", false, "a,b\nx,1\nx|,2|\ny,1\n");
    sort("n\n9007199254740993|\n9007199254740992\n", false, "n\n9007199254740992\n9007199254740993|\n");
    sort("a,b\n1,2|\n3,4\n", false, "a,b\n1,2|\n3,4\n");
    assert!(message(&t).contains("already sorted by “b”"), "{}", message(&t));
    // Who knows better can say so.
    let v = open(&mut t, "b|\na\n");
    t.run("csv_toggle_header", "");
    t.run("csv_sort", "");
    assert_eq!(t.app.text(v), "a\nb\n");
}

#[test]
fn other_delimiters() {
    let mut t = start("csv-delimiters");
    // With semicolons a comma may be a decimal one.
    check(&mut t, "a;n|\nx;1,5\ny;1,25\n", "csv_sort", "", "a;n|\ny;1,25\nx;1,5\n");
    check(&mut t, "a\tb,|c\n1\t2\n", "csv_move_column", r#"{"forward": false}"#, "b,|c\ta\n2\t1\n");
    let v = open(&mut t, "");
    t.app.set_text(v, "a|\"b|\"|c\n1|2|3\n");
    t.app.select(v, vec![Region::caret(3)]);
    t.run("csv_delete_column", "");
    assert_eq!(t.app.text(v), "a|c\n1|3\n");
    // The one of the syntax counts, whatever the text looks like.
    let v = t.open("CSV (Semicolon)", "a,1;b|,2\n");
    t.run("csv_delete_column", "");
    assert_eq!(t.app.text(v), "a,1\n");
    // One can choose, too.
    let v = open(&mut t, "a;b,c|\n1;2,3\n");
    t.run("csv_set_delimiter", r#"{"delimiter": ","}"#);
    done(&mut t);
    assert_eq!(screen(&t, v)[1], "1;2,  3");
    t.run("csv_delete_column", "");
    assert_eq!(t.app.text(v), "a;b\n1;2\n");
    t.run("undo", "");
    t.run("csv_set_delimiter", "");
    t.keys("down enter");
    done(&mut t);
    assert_eq!(screen(&t, v)[1], "1;  2,3");
    assert!(t.app.buffer(v).syntax().contains("(Rainbow, Semicolon)"));
    t.open("Plain Text", "a,b");
    for command in ["csv_sort", "csv_delete_column", "csv_filter", "csv_show_all"] {
        assert!(!t.app.is_enabled(command, &Default::default()));
    }
}

#[test]
fn a_file_keeps_its_form() {
    let mut t = start("csv-file");
    let before = b"\xEF\xBB\xBFid,name,n\r\n1,\"a\r\nb\",2\r\n\r\n2,\"x\"\"\",1";
    let path = t.home.join("some.csv");
    std::fs::write(&path, before).unwrap();
    let v = t.app.open_file(t.w, &path, Default::default()).unwrap();
    t.app.select(v, vec![Region::caret(t.app.text(v).len())]);
    t.run("csv_sort", "");
    t.run("csv_move_column", r#"{"forward": false}"#);
    t.app.save(v);
    done(&mut t);
    let after = b"\xEF\xBB\xBFid,n,name\r\n2,1,\"x\"\"\"\r\n\r\n1,2,\"a\r\nb\"";
    assert_eq!(std::fs::read(&path).unwrap(), after, "{}", message(&t));
}

#[test]
fn nothing_happens_to_broken_tables() {
    let mut t = start("csv-broken");
    let text = "a,b\n1,2|\n3,\"4\n5,6\n";
    let commands = ["csv_delete_column", "csv_add_column", "csv_move_column", "csv_sort"];
    for command in commands {
        check(&mut t, text, command, r#"{"forward": false}"#, text);
        assert!(message(&t).contains("line 3 is never closed"), "{}", message(&t));
    }
    for (text, about) in
        [("a,b\n1,2\n|", "not in a cell"), ("|", "not in a cell"), ("# x|\na,b\n", "not in a cell")]
    {
        for command in commands.iter().chain(&["csv_copy_column", "csv_select_column"]) {
            check(&mut t, text, command, "", text);
            assert!(message(&t).contains(about), "{}", message(&t));
        }
    }
    let v = open(&mut t, "a,b|\n1,2\n");
    t.app.buffer_mut(v).read_only = true;
    t.run("csv_delete_column", "");
    assert!(message(&t).contains("cannot be changed") && t.app.text(v) == "a,b\n1,2\n");
}

#[test]
fn cells() {
    let mut t = start("csv-cells");
    check(
        &mut t,
        "a,b,c\n1,|2,3\n4\n5,\"6,\"\"\",7\n",
        "csv_select_column",
        "",
        "a,«b»,c\n1,«2»,3\n4\n5,\"«6,\"\"»\",7\n",
    );
    t.run("csv_copy_column", "");
    assert_eq!(t.app.platform.clipboard().unwrap(), "b\n2\n\n\"6,\"\"\"\n");
    open(&mut t, "a,b|b\n\n# one, two\n1,\"2\n,3\",4\nx");
    let mut go = |keys: &str, text: &str| {
        t.keys(keys);
        assert_eq!(t.shown(), text);
    };
    go("ctrl+alt+right", "a,bb\n\n# one, two\n«1»,\"2\n,3\",4\nx");
    go("ctrl+alt+right", "a,bb\n\n# one, two\n1,\"«2\n,3»\",4\nx");
    go("ctrl+alt+right", "a,bb\n\n# one, two\n1,\"2\n,3\",«4»\nx");
    go("ctrl+alt+right", "a,bb\n\n# one, two\n1,\"2\n,3\",4\n«x»");
    go("ctrl+alt+right", "a,bb\n\n# one, two\n1,\"2\n,3\",4\n«x»");
    go("ctrl+alt+left ctrl+alt+left", "a,bb\n\n# one, two\n1,\"«2\n,3»\",4\nx");
    go("ctrl+alt+left ctrl+alt+left ctrl+alt+left", "«a»,bb\n\n# one, two\n1,\"2\n,3\",4\nx");
    go("ctrl+alt+left", "«a»,bb\n\n# one, two\n1,\"2\n,3\",4\nx");
}

#[test]
fn aligned_columns() {
    let mut t = start("csv-align");
    let v = open(&mut t, "id,name,n\n1,\"a,b\",22\n\n# x,y\n10000,漢字,3\n2,\"p\nq,r\",4|\n");
    let rows = [
        "   id,  name,    n",
        "    1,  \"a,b\",  22",
        "",
        "# x,y",
        "10000,  漢字,    3",
        "    2,  \"p",
        "        q,r\",    4",
        "",
    ];
    wait_for(&mut t, v, &rows);
    t.keys("left right");
    assert_eq!(t.app.view(v).status.get("csv_column").unwrap(), "Column 3: n");
    // At once while typing.
    t.type_("44");
    assert_eq!(screen(&t, v)[0], "   id,  name,     n");
    t.run("undo", "");
    wait_for(&mut t, v, &rows);
    t.run("csv_toggle_align", "");
    assert_eq!(screen(&t, v)[0], "id,name,n");
    assert_eq!(t.app.text(v), "id,name,n\n1,\"a,b\",22\n\n# x,y\n10000,漢字,3\n2,\"p\nq,r\",4\n");
    t.run("csv_toggle_align", "");
    wait_for(&mut t, v, &rows);
    // No longer when it is another kind of text.
    t.run("set_file_type", r#"{"syntax": "Packages/Text/Plain text.tmLanguage"}"#);
    assert_eq!((screen(&t, v)[0].as_str(), t.app.view(v).status.get("csv_column")), ("id,name,n", None));
    let v = open(&mut t, "a\tb\nlong\tc\n");
    wait_for(&mut t, v, &["a→     b", "long→  c", ""]);
}

#[test]
fn filters() {
    let mut t = start("csv-filter");
    let text = "id,who,n\n1,Ann,5\n2,|Bob,\n3,anna,70\n4,\"Ann, B\",9\n";
    let v = open(&mut t, text);
    let ids = |t: &Test| -> String {
        screen(t, v).iter().map(|l| l.trim_start().split(',').next().unwrap().to_owned() + " ").collect()
    };
    let filter = |t: &mut Test, v: ViewId, at: usize, query: &str| {
        t.app.select(v, vec![Region::caret(at)]);
        t.run("csv_filter", &format!(r#"{{"query": "{query}"}}"#));
        done(t);
        ids(t)
    };
    for (query, shown) in [
        ("ANN", "id 1 3 4  "),
        ("!ann", "id 2  "),
        ("=ann", "id 1  "),
        ("!= Ann", "id 2 3 4  "),
        ("> ann", "id 2 3 4  "),
        ("nobody", "id  "),
        ("", "id 1 2 3 4  "),
    ] {
        assert_eq!(filter(&mut t, v, 3, query), shown, "{query}");
    }
    for (query, shown) in [("> 5", "id 3 4  "), ("<=9.0", "id 1 4  "), ("=", "id 2  "), ("!=", "id 1 3 4  ")]
    {
        assert_eq!(filter(&mut t, v, 7, query), shown, "{query}");
    }
    // Together with one of another column. Everyone can see that it is on.
    assert_eq!(filter(&mut t, v, 3, "ann"), "id 1 3 4  ");
    assert_eq!(filter(&mut t, v, 7, "> 5"), "id 3 4  ");
    assert_eq!(t.app.view(v).status.get("csv_filter").unwrap(), "Filter: 2 of 4 rows");
    let note = t.app.view(v).phantoms()[0].clone();
    assert!(note.html.contains("who <b>ann</b>, n <b>&gt; 5</b>") && note.html.contains("Show All"));
    // Commands for columns change all rows, and the filter goes along.
    t.run("csv_move_column", r#"{"forward": false}"#);
    done(&mut t);
    assert_eq!(t.app.text(v), "id,n,who\n1,5,Ann\n2,,Bob\n3,70,anna\n4,9,\"Ann, B\"\n");
    assert_eq!(ids(&t), "id 3 4  ");
    t.app.select(v, vec![Region::caret(0)]);
    t.run("csv_sort", r#"{"reverse": true}"#);
    done(&mut t);
    assert_eq!(ids(&t), "id 4 3  ");
    t.run("csv_copy_column", "");
    assert_eq!(t.app.platform.clipboard().unwrap(), "id\n4\n3\n");
    t.run("undo", "");
    done(&mut t);
    assert_eq!(ids(&t), "id 3 4  ");
    // The next cell is one that is shown.
    t.app.select(v, vec![Region::caret(8)]);
    t.run("csv_move", "");
    assert_eq!(t.app.view(v).selection.first().range(), 24..25);
    let note = t.app.view(v).phantoms()[0].clone();
    note.on_navigate.unwrap()(&mut t.app, note.id, "all");
    assert_eq!(ids(&t), "id 1 2 3 4  ");
    assert!(t.app.view(v).phantoms().is_empty() && !t.app.view(v).status.contains_key("csv_filter"));
    // By typing into a panel, where it is seen at once.
    t.app.select(v, vec![Region::caret(0)]);
    t.run("csv_filter", "");
    t.type_("4");
    assert!(t.until(|app| !app.view(v).hidden_lines().is_empty()));
    assert_eq!(ids(&t), "id 4  ");
    t.keys("escape");
    assert_eq!(ids(&t), "id 1 2 3 4  ");
    t.run("csv_filter", "");
    t.type_("3");
    t.keys("enter");
    done(&mut t);
    assert_eq!(ids(&t), "id 3  ");
    t.run("csv_show_all", "");
    // What was typed does not come back later.
    std::thread::sleep(std::time::Duration::from_millis(200));
    t.settle();
    assert_eq!(ids(&t), "id 1 2 3 4  ");
    t.app.select(v, vec![Region::caret(12)]);
    t.run("csv_filter", r#"{"this": true}"#);
    done(&mut t);
    assert_eq!(ids(&t), "id 1  ");
    clean(&t);
}

/// Numbers that look random and are the same each time.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// A slow and simple reader: a row for each line, and none for blank ones.
fn read(text: &str, sep: char) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell) = (vec![], vec![], String::new());
    let (mut quoted, mut chars) = (false, text.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => cell.push(chars.next().unwrap()),
            '"' if quoted || cell.trim_start_matches(' ').is_empty() => quoted = !quoted,
            c if c == sep && !quoted => {
                row.push(std::mem::take(&mut cell));
                continue;
            }
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                continue;
            }
            _ => {}
        }
        cell.push(c);
    }
    row.push(cell);
    rows.push(row);
    rows
}

fn write(rows: &[Vec<String>], sep: char) -> String {
    let lines: Vec<_> = rows.iter().map(|r| r.join(&sep.to_string())).collect();
    lines.join("\n")
}

fn is_blank(row: &[String]) -> bool {
    row.len() == 1 && row[0].trim_matches(' ').is_empty()
}

#[test]
fn random_tables() {
    let mut t = start("csv-random");
    let mut random = Random(0x9E3779B97F4A7C15);
    let mut changed = 0;
    for round in 0..600 {
        let sep = [',', ';', '\t', '|'][random.below(4)];
        // No names, and a delimiter in the first line.
        let mut text = format!("7{sep}k{sep}1");
        for _ in 0..random.below(12) {
            text.push('\n');
            for i in 0..random.below(5) {
                if i > 0 {
                    text.push(sep);
                }
                let cells = [
                    "", " ", "12", "-3", "x", "é漢", " \"q\" ", "a\"b\"", "\"\"\"\"", "\"\n\"", "\"\"z",
                    "🎉", "7",
                ];
                match random.below(cells.len() + 2) {
                    n if n < cells.len() => text += cells[n],
                    _ => text += &format!("\"1{sep}\n\n{sep}\"\"2\""),
                }
            }
        }
        let before = read(&text, sep);
        assert_eq!(write(&before, sep), text);
        let v = t.open(RAINBOW, "");
        t.app.set_text(v, &text);
        // At the start of some cell.
        let row = loop {
            let row = random.below(before.len());
            if !is_blank(&before[row]) {
                break row;
            }
        };
        let column = random.below(before[row].len());
        let mut start = before[..row].to_vec();
        start.push(before[row][..column].to_vec());
        start[row].push(String::new());
        t.app.select(v, vec![Region::caret(write(&start, sep).len())]);

        let mut after = before.clone();
        let (command, args) = [
            ("csv_delete_column", ""),
            ("csv_add_column", r#"{"after": false}"#),
            ("csv_add_column", r#"{"after": true}"#),
            ("csv_move_column", r#"{"forward": false}"#),
            ("csv_move_column", r#"{"forward": true}"#),
            ("csv_sort", ""),
            ("csv_sort", r#"{"reverse": true}"#),
        ][random.below(7)];
        for r in after.iter_mut().filter(|r| !is_blank(r)) {
            let n = r.len();
            match command {
                "csv_delete_column" if column < n => drop(r.remove(column)),
                "csv_add_column" => {
                    let at = column + usize::from(args.contains("true"));
                    if at <= n {
                        r.insert(at, String::new());
                    }
                }
                "csv_move_column" => {
                    let left = if args.contains("true") { column } else { column.wrapping_sub(1) };
                    if left < n {
                        r.resize(n.max(left + 2), String::new());
                        r.swap(left, left + 1);
                        // One that is empty now is not needed at the end.
                        r.truncate(if n == left + 1 { n + 1 } else { n });
                    }
                }
                _ => {}
            }
        }
        if command == "csv_sort" {
            let places: Vec<_> = (0..before.len()).filter(|i| !is_blank(&before[*i])).collect();
            let mut rows: Vec<_> = places.iter().map(|i| before[*i].clone()).collect();
            let key = |r: &Vec<String>| {
                let s = r.get(column).map_or("", |c| c.trim_matches(' '));
                let s = match s.strip_prefix('"') {
                    Some(s) => s.replace("\"\"", "\u{1}").replace('"', "").replace('\u{1}', "\""),
                    None => s.to_owned(),
                };
                let number = s.parse::<i32>().ok();
                (if number.is_some() { 1 } else { 2 }, number, s.replace('é', "e").replace('1', "01"))
            };
            let empty = |r: &Vec<String>| key(r).2.is_empty();
            rows.sort_by(|a, b| {
                let order = key(a).cmp(&key(b));
                let order = if args.is_empty() { order } else { order.reverse() };
                empty(a).cmp(&empty(b)).then(if empty(a) && empty(b) {
                    std::cmp::Ordering::Equal
                } else {
                    order
                })
            });
            for (i, r) in places.into_iter().zip(rows) {
                after[i] = r;
            }
        }
        t.run(command, args);
        // A slow machine does it in several parts.
        assert!(t.until(|app| !app.view(v).status.contains_key("csv_job")));
        clean(&t);
        let (text_after, expected) = (t.app.text(v), write(&after, sep));
        // One without which nothing would be left, or that is at the edge.
        let refused = message(&t).contains("there is no") && text_after == text;
        assert!(
            text_after == expected || refused,
            "{round}: {command} {args} in column {column} of\n{text}\n--- is\n{text_after}\n--- and not\n{expected}"
        );
        if text_after != text {
            changed += 1;
            t.run("undo", "");
            assert_eq!(t.app.text(v), text);
        }
        t.app.window_mut(t.w).unwrap().message = None;
        t.app.close_view(v);
    }
    assert!(changed > 400);
}

#[test]
fn large_tables() {
    let mut t = start("csv-large");
    let mut text = "n,text\n".to_owned();
    for i in 0..60_000 {
        text += &format!("{},\"some, {i}\"\n", (i * 7919) % 60_000);
    }
    let v = open(&mut t, &text);
    t.app.select(v, vec![Region::caret(7)]);
    t.run("csv_sort", "");
    // Only a part is done, and none of it can be seen.
    assert!(t.app.view(v).status["csv_job"].starts_with("Sorting…"));
    assert!(t.app.text(v) == text);
    t.app.run_tasks();
    t.type_("5");
    done(&mut t);
    assert!(message(&t).contains("“Sorting” was stopped"), "{}", message(&t));
    assert!(t.app.text(v) == text.replacen("\n0", "\n50", 1));
    t.run("undo", "");
    t.run("csv_sort", "");
    done(&mut t);
    let sorted = t.app.text(v);
    let numbers: Vec<_> =
        sorted.lines().skip(1).map(|l| l.split(',').next().unwrap().parse::<u32>().unwrap()).collect();
    assert!(numbers.into_iter().eq(0..60_000) && sorted.len() == text.len());
    t.run("undo", "");
    assert!(t.app.text(v) == text);
}

#[test]
fn difficult_tables_take_little_time() {
    let mut t = start("csv-difficult");
    let begin = std::time::Instant::now();
    // Without a delimiter nothing may look for one up to the end in each row.
    let one: String = (0..40_000).rev().map(|i| format!("value {i}\n")).collect();
    let v = open(&mut t, &format!("name\n|{one}"));
    t.run("csv_sort", "");
    done(&mut t);
    assert!(t.app.text(v).starts_with("name\nvalue 0\nvalue 1\n"), "{}", message(&t));
    // Nor do long cells keep the editor busy.
    let (blanks, digits) = (" ".repeat(100_000), "1".repeat(100_000));
    let v = open(&mut t, &format!("a,b\n|x{blanks}x,{digits}y\n1,2\n"));
    t.run("csv_sort", "");
    done(&mut t);
    assert!(t.app.text(v).starts_with("a,b\n1,2\nx  "), "{}", message(&t));
    assert!(begin.elapsed() < std::time::Duration::from_secs(30), "{:?}", begin.elapsed());
}
