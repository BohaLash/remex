//! Runs plugins against an editor without a screen.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::{Value, json, map};
use remex_editor::phantom::Place;
use remex_editor::{Effect, Region};
use std::time::{Duration, Instant};

fn with(name: &str, code: &str) -> Test {
    let mut t = Test::new(name);
    t.file("Packages/Tool/tool.lua", code);
    t.app.reload_packages();
    remex_lua::install(&mut t.app);
    t.settle();
    t
}

fn run(t: &mut Test, name: &str, args: &str) {
    let args = json::parse(args).unwrap();
    assert!(t.app.run(name, &args), "{name} is unknown: {:?}", t.app.console);
}

#[test]
fn text_commands() {
    let mut t = with(
        "lua-text",
        r#"
        remex.text_command("shout", function(view, args)
          for _, r in ipairs(view:sel()) do
            view:replace(r, view:substr(r):upper() .. (args["end"] or ""))
          end
          view:insert(0, "é")
          view:insert(view:size(), "!")
        end)
        "#,
    );
    let v = t.open("", "one «two» three");
    run(&mut t, "shout", r#"{"end": "?"}"#);
    assert_eq!(t.app.text(v), "éone TWO? three!");
    // Everything a command does is undone at once.
    run(&mut t, "undo", "null");
    assert_eq!(t.app.text(v), "one two three");
}

#[test]
fn positions_and_regions() {
    let mut t = with("lua-regions", "");
    t.open("", "żółw one_two\nThree|");
    let mut eval = |code: &str| {
        t.app.console.clear();
        let host = t.app.plugins.hosts[0].clone();
        host.run_window(&mut t.app, None, "eval", &map! { "code" => code }.into());
        t.app.console.join("|")
    };
    assert_eq!(eval("view:size()"), "18");
    assert_eq!(eval("view:word(6)"), "(5, 12)");
    assert_eq!(eval("view:substr(view:word(2))"), "żółw");
    assert_eq!(eval("view:rowcol(15)"), "1\t2");
    assert_eq!(eval("view:text_point(1, 1)"), "14");
    assert_eq!(eval("view:find('[A-Z]', 0)"), "(13, 14)");
    assert_eq!(eval("#view:find_all('e')"), "3");
    assert_eq!(eval("view:sel()[1]:is_empty()"), "true");
    assert_eq!(eval("view:line(3)"), "(0, 12)");
    assert_eq!(eval("view:classify(0) & remex.class.line_start"), "64");
    assert_eq!(eval("view:classify(9)"), "528");
    assert_eq!(eval("remex.find_program('sh'):match('^/.*/sh$') ~= nil"), "true");
    assert_eq!(eval("remex.find_program('no-such-program')"), "");
    assert_eq!(eval("x = {1, 2}"), "");
    assert_eq!(eval("x"), "[1,2]");
    assert_eq!(eval("view == window:active_view()"), "true");
    assert!(eval("view:nothing()").contains("there is no such function"));
    assert!(eval("1 +").contains("console:1"));
}

#[test]
fn events_and_contexts() {
    let mut t = with(
        "lua-events",
        r#"
        local log = {}
        for _, e in ipairs { "new", "modified", "selection_modified", "pre_save", "post_save" } do
          remex.on(e, function(view) log[#log + 1] = e end)
        end
        remex.on("modified", { selector = "source.never" }, function() log[#log + 1] = "wrong" end)
        remex.on("query_context", function(view, key, op, operand)
          if key == "tool_ready" then return operand == true end
        end)
        remex.on("text_command", function(view, name, args)
          if name == "left_delete" then return "insert", { characters = "<" } end
        end)
        remex.on("query_completions", function(view, prefix, at)
          return { { trigger = "hello_lua", contents = "hello()", kind = "function" }, "plain" }
        end)
        remex.app_command("dump", function() print(table.concat(log, " ")) end)
        "#,
    );
    let file = t.file("a.txt", "");
    let v = t.app.open_file(t.w, &file, Default::default()).unwrap();
    t.type_("he");
    t.app.save(v);
    run(&mut t, "dump", "null");
    let line = t.app.console.last().unwrap().clone();
    assert!(line.contains("modified selection_modified"), "{line}");
    assert!(line.ends_with("pre_save post_save"), "{line}");
    assert!(!line.contains("wrong"));
    run(&mut t, "auto_complete", "null");
    assert!(t.app.completions.shown.iter().any(|c| c.item.contents == "hello()"));
    run(&mut t, "left_delete", "null");
    assert_eq!(t.app.text(v), "he<");
    let mut c = remex_editor::keymap::Condition {
        key: "tool_ready".into(),
        op: remex_editor::keymap::Op::Equal,
        operand: Value::Bool(true),
        match_all: false,
    };
    assert!(t.app.check(&c));
    c.operand = Value::Bool(false);
    assert!(!t.app.check(&c));
}

#[test]
fn panels_timers_and_processes() {
    let mut t = with(
        "lua-panels",
        r#"
        remex.window_command("pick", function(window, args)
          window:show_quick_panel({ "first", { trigger = "second" } }, function(i)
            window:show_input_panel("Name", "x", function(text) print("picked", i, text) end)
          end)
        end)
        remex.app_command("work", function()
          remex.set_timeout(function() print("timer") end, 1)
          remex.spawn({ "/bin/cat" }, { input = "from cat" }, function(r) print(r.code, r.stdout) end)
          remex.ask("Sure?", { "Yes", "No" }, function(i) print("answer", i) end)
        end, { is_enabled = function(args) return args.off ~= true end })
        "#,
    );
    t.open("", "|");
    run(&mut t, "pick", "null");
    run(&mut t, "move_selection", r#"{"by": 1}"#);
    run(&mut t, "select", "null");
    t.type_("y");
    run(&mut t, "select", "null");
    assert_eq!(t.app.console.last().unwrap(), "picked\t2\txy");
    run(&mut t, "work", "null");
    let ask = t.app.effects.iter().position(|e| matches!(e, Effect::Ask(..))).unwrap();
    let Effect::Ask(_, _, done) = t.app.effects.remove(ask) else { unreachable!() };
    done(&mut t.app, 1);
    let begin = Instant::now();
    while !["timer", "0\tfrom cat", "answer\t2"].iter().all(|l| t.app.console.iter().any(|c| c == l)) {
        assert!(begin.elapsed() < Duration::from_secs(5), "{:?}", t.app.console);
        t.settle();
    }
    assert!(t.app.is_enabled("work", &Value::Null));
    assert!(!t.app.is_enabled("work", &map! { "off" => true }.into()));
}

#[test]
fn errors_and_changes() {
    let mut t = with(
        "lua-errors",
        r#"
        local other = require "Tool.lib.other"
        remex.app_command("bad", function() local x = nil; x.y = 1 end)
        remex.app_command("value", function() print(other.value) end)
        "#,
    );
    // The module was missing, so the plugin did not get far.
    assert!(t.app.console.iter().any(|l| l.contains("Tool.lib.other")), "{:?}", t.app.console);
    let lib = t.file("Packages/Tool/lib/other.lua", "return { value = 1 }");
    t.app.files_changed(&[lib]);
    t.settle();
    run(&mut t, "value", "null");
    assert_eq!(t.app.console.last().unwrap(), "1");
    let lib = t.file("Packages/Tool/lib/other.lua", "return { value = 22 }");
    t.app.files_changed(&[lib]);
    t.settle();
    run(&mut t, "value", "null");
    assert_eq!(t.app.console.last().unwrap(), "22");
    run(&mut t, "bad", "null");
    let problem = t.app.console.last().unwrap();
    assert!(problem.contains("Packages/Tool/tool.lua:3") && problem.contains("traceback"), "{problem}");
}

/// The example of the guide does what it says.
#[test]
fn guide() {
    let guide = include_str!("../../../docs/plugins.md");
    let code = guide.split("```lua\n").nth(1).and_then(|s| s.split("```").next()).unwrap();
    let mut t = with("lua-guide", code);
    assert!(t.app.console.is_empty(), "{:?}", t.app.console);
    let v = t.open("", "«one» two");
    run(&mut t, "shout", "{}");
    assert_eq!(t.app.text(v), "ONE! two");
}

#[test]
fn phantoms() {
    let mut t = with(
        "lua-phantoms",
        r#"
        remex.text_command("hint", function(view)
          view:set_phantoms("k", {
            { region = remex.region(1, 2), html = "<a href='x'>go</a>", place = "below",
              on_navigate = function(href) print("went to " .. href) end },
            { region = remex.region(3), html = "plain" },
          })
        end)
        remex.text_command("no_hint", function(view) view:erase_phantoms("k") end)
        "#,
    );
    let v = t.open("", "żółw|");
    run(&mut t, "hint", "null");
    let list = t.app.view(v).phantoms().to_vec();
    assert_eq!(list.len(), 2, "{:?}", t.app.console);
    assert_eq!((list[0].region, list[0].place), (Region::new(2, 4), Place::Below));
    list[0].on_navigate.clone().unwrap()(&mut t.app, list[0].id, "there");
    assert!(t.app.console.iter().any(|l| l.contains("went to there")), "{:?}", t.app.console);
    run(&mut t, "no_hint", "null");
    assert!(t.app.view(v).phantoms().is_empty());
}

#[test]
fn sheets() {
    let mut t = with(
        "lua-sheets",
        r#"
        remex.window_command("page", function(window)
          sheet = window:new_html_sheet("Doc", "<a href='x'>go</a>", {
            on_navigate = function(href) print("to", href) end,
            on_close = function() print("closed", sheet:is_valid()) end,
          })
          sheet:set_contents("<b id=b>new</b>")
          sheet:show("b", true)
          sheet:set_name("Other")
          print(sheet:window() == window, #window:views())
        end)
        remex.window_command("close_page", function() print(sheet:close()) end)
        "#,
    );
    t.open("", "text");
    run(&mut t, "page", "null");
    let v = t.app.focused_view().unwrap();
    let page = t.app.view(v).page.clone().unwrap();
    assert_eq!((&*page.html, page.show), ("<b id=b>new</b>", Some(("b".to_owned(), true))));
    assert_eq!(t.app.buffer(v).name, "Other");
    page.on_navigate.unwrap()(&mut t.app, "there");
    run(&mut t, "close_page", "null");
    assert_eq!(t.app.console, ["true\t1", "to\tthere", "closed\tfalse", "true"]);
}

#[test]
fn closing_a_tab_activates_the_next() {
    let code = r#"remex.on("activated", function(view) print("now", view:substr({0, 3})) end)"#;
    let mut t = with("lua-activated", code);
    let one = t.open("", "one");
    let two = t.open("", "two");
    let three = t.open("", "three");
    t.app.console.clear();
    t.app.close_view(three);
    assert_eq!(t.app.console, ["now\ttwo"]);
    // Not if it was not the active one.
    t.app.close_view(one);
    assert_eq!((t.app.console.len(), t.app.focused_view()), (1, Some(two)));
}

#[test]
fn annotations() {
    let mut t = with(
        "lua-annotations",
        r#"
        remex.text_command("note", function(view)
          local flags = remex.region_flags.hidden
          view:add_regions("k", { remex.region(3) }, { flags = flags, annotations = { "a &lt;b&gt; <i>c</i>" } })
        end)
        "#,
    );
    let v = t.open("", "one|");
    run(&mut t, "note", "null");
    assert_eq!(t.app.view(v).regions["k"].annotations, ["a <b> c"]);
}

#[test]
fn processes_get_bytes_and_variables() {
    let mut t = with(
        "lua-bytes",
        r#"
        remex.app_command("work", function()
          remex.spawn({ "/bin/cat" }, { input = "\xff\0\r\n\xe9" }, function(r)
            print("same", r.stdout == "\xff\0\r\n\xe9")
          end)
          local show = { "/bin/sh", "-c", "echo ${HOME-none} $OWN" }
          remex.spawn(show, { env = { HOME = false, OWN = "x" } }, function(r) print("env", r.stdout) end)
          remex.spawn({ "/no/such/program" }, function(r) print("failed", r.code, #r.stderr > 0) end)
        end)
        "#,
    );
    run(&mut t, "work", "null");
    let want = ["same\ttrue", "env\tnone x\n", "failed\t-1\ttrue"];
    let done = |a: &mut remex_editor::App| want.iter().all(|l| a.console.iter().any(|c| c == l));
    assert!(t.until(done), "{:?}", t.app.console);
}

#[test]
fn changes() {
    let mut t = with(
        "lua-changes",
        r#"
        remex.text_command("changes", function(view, args)
          if args.old then view:set_reference_document(args.old) end
          for _, c in ipairs(view:changes()) do print(c.region, c.old, c.region:is_empty()) end
        end)
        "#,
    );
    t.open("", "ż\nTWO\nfour\n|");
    run(&mut t, "changes", "null");
    run(&mut t, "changes", r#"{"old": "ż\ntwo\nthree\nfour\nfive\n"}"#);
    assert_eq!(t.app.console, ["(2, 6)\ttwo\nthree\n\tfalse", "(11, 11)\tfive\n\ttrue"]);
}

#[test]
fn encoded_text() {
    let mut t = with(
        "lua-encoded",
        r#"
        remex.text_command("encode", function(view)
          print(view:encoded() == "\xe9\r\nx")
          view:set_encoding("UTF-8 with BOM")
          print(view:encoded() == "\xef\xbb\xbf\u{e9}\r\nx")
          view:set_encoding("Western (Windows 1252)")
          view:insert(0, "ł")
          print(view:encoded() == nil)
        end)
        "#,
    );
    let path = t.home.join("old.txt");
    std::fs::write(&path, b"\xe9\r\nx").unwrap();
    let v = t.app.open_file(t.w, &path, Default::default()).unwrap();
    run(&mut t, "encode", "null");
    assert_eq!(t.app.console, ["true"; 3]);
    // Saving writes the same.
    run(&mut t, "undo", "null");
    t.app.buffer_mut(v).encoding = remex_text::Encoding::from_name("UTF-8 with BOM").unwrap();
    assert!(t.app.save(v));
    assert_eq!(std::fs::read(&path).unwrap(), "\u{feff}é\r\nx".as_bytes());
}

/// Also in coroutines, which have their own state.
#[test]
fn endless_plugins_are_stopped() {
    let mut t = with(
        "lua-endless",
        r#"
        remex.app_command("spin", function()
          print(coroutine.resume(coroutine.create(function() while true do end end)))
        end)
        "#,
    );
    run(&mut t, "spin", "null");
    assert!(
        t.app.console.iter().any(|l| l.contains("blocked the editor for too long")),
        "{:?}",
        t.app.console
    );
}
