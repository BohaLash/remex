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
    assert_eq!(eval("({ a = {}, b = remex.list() }).b"), "[]");
    assert_eq!(
        eval("remex.encode_value({ remex.list(), {}, remex.null, remex.list({ 1 }) })"),
        "[[],{},null,[1]]"
    );
    assert_eq!(
        eval("remex.encode_value(remex.decode_value('[[], {}, [[]], {\"a\": []}]'))"),
        r#"[[],{},[[]],{"a":[]}]"#
    );
    assert_eq!(eval("#remex.decode_value('[]')"), "0");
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
fn completions_that_arrive_later() {
    let mut t = with(
        "lua-later",
        r#"
        local ask, n = nil, 0
        remex.on("query_completions", function(view, prefix, at, answer)
          ask, n = answer, n + 1
          return nil, prefix == ""
        end)
        remex.app_command("answer", function(args) ask(args.items, args.options) end)
        remex.app_command("count", function() print("asked " .. n) end)
        "#,
    );
    let shown = |t: &Test| {
        let shown = t.app.completions.shown.iter();
        shown.map(|c| c.item.trigger.clone()).collect::<Vec<_>>()
    };
    let v = t.open("", "other |");
    // Nothing else is shown while it is waited for.
    run(&mut t, "auto_complete", "null");
    assert!(shown(&t).is_empty());
    // Who types on gets what fits,
    t.type_("on");
    std::thread::sleep(Duration::from_millis(60));
    t.settle();
    run(&mut t, "answer", r#"{"items": ["one", "two", "only"]}"#);
    assert_eq!(shown(&t), ["one", "only"]);
    // in the order of the plugin if it wants, and is asked again for more.
    run(&mut t, "auto_complete", "null");
    run(
        &mut t,
        "answer",
        r#"{"items": ["loon", "on"], "options": {"words": false, "files": false, "ordered": true, "dynamic": true}}"#,
    );
    assert_eq!(shown(&t), ["loon"]);
    t.type_("e");
    run(&mut t, "answer", r#"{"items": ["one more"]}"#);
    assert_eq!(shown(&t), ["one more"]);
    run(&mut t, "count", "null");
    assert_eq!(t.app.console.last().unwrap(), "asked 3");
    // Who goes elsewhere gets nothing.
    run(&mut t, "hide_auto_complete", "null");
    run(&mut t, "auto_complete", "null");
    run(&mut t, "answer", r#"{"items": []}"#);
    run(&mut t, "auto_complete", "null");
    t.app.select(v, vec![Region::caret(0)]);
    run(&mut t, "move", r#"{"by": "characters", "forward": true}"#);
    run(&mut t, "answer", r#"{"items": ["other", "one"]}"#);
    assert!(shown(&t).is_empty(), "{:?}", shown(&t));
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

/// Also in coroutines, which have their own state, and if a plugin goes on.
#[test]
fn endless_plugins_are_stopped() {
    let mut t = with(
        "lua-endless",
        r#"
        local function spin() while true do end end
        remex.app_command("spin", function()
          print("resume", coroutine.resume(coroutine.create(spin)))
          print("wrap", pcall(coroutine.wrap(spin)))
          print("inner", coroutine.wrap(function()
            coroutine.wrap(function() end)()
            return coroutine.resume(coroutine.create(spin))
          end)())
          local outer
          outer = coroutine.create(function()
            return coroutine.resume(coroutine.create(function()
              -- This fails, as that one waits for this one.
              assert(not pcall(coroutine.close, outer))
              spin()
            end))
          end)
          print("outer", select(2, coroutine.resume(outer)))
          print("pcall", pcall(spin))
          spin()
        end)
        remex.app_command("count", function()
          local n = 0
          for i = 1, 3000000 do n = n + 1 end
          print("counted", n)
        end)
        "#,
    );
    let begin = Instant::now();
    run(&mut t, "spin", "null");
    assert!(begin.elapsed() > Duration::from_secs(10));
    let console = std::mem::take(&mut t.app.console);
    let stopped = |l: &String| l.contains("tool.lua:2: stopped, because it blocked the editor for too long");
    assert_eq!(console.len(), 6, "{console:?}");
    assert!(console.iter().all(stopped), "{console:?}");
    for (line, what) in
        console.iter().zip(["resume\tfalse", "wrap\tfalse", "inner\tfalse", "outer\tfalse", "pcall\tfalse"])
    {
        assert!(line.starts_with(what), "{line}");
    }
    assert!(console[5].contains("stack traceback"), "{console:?}");
    // The next one has all of its time again.
    run(&mut t, "count", "null");
    assert_eq!(t.app.console, ["counted\t3000000"]);
}

/// These are not those of Lua, as the editor has to know which one runs.
#[test]
fn coroutines_work_as_usual() {
    let mut t = with("lua-coroutines", "");
    let mut eval = |code: &str| {
        t.app.console.clear();
        let host = t.app.plugins.hosts[0].clone();
        host.run_window(&mut t.app, None, "eval", &map! { "code" => code }.into());
        t.app.console.join("|")
    };
    assert_eq!(
        eval("f = coroutine.wrap(function(a, b) local c = coroutine.yield(a + b, nil) return c, nil end)"),
        ""
    );
    assert_eq!(eval("select('#', f(1, 2))"), "2");
    assert_eq!(eval("f('x')"), "x\tnil");
    assert!(eval("f()").contains("cannot resume dead coroutine"));
    assert!(eval("coroutine.wrap(function() error('no') end)()").contains("no"));
    assert_eq!(eval("select(2, pcall(coroutine.wrap(function() error({ 7 }) end)))[1]"), "7");
    assert_eq!(
        eval("coroutine.resume(coroutine.create(function(...) return select('#', ...) end), nil, nil)"),
        "true\t2"
    );
    assert!(eval("coroutine.resume(1)").contains("thread expected"));
    assert!(eval("coroutine.close(coroutine.running())").contains("cannot close a running coroutine"));
    assert_eq!(
        eval(
            "co = coroutine.create(function() local x <close> = setmetatable({}, { __close = function() print('closed') end }) coroutine.yield() end)"
        ),
        ""
    );
    assert_eq!(eval("coroutine.resume(co)"), "true");
    assert_eq!(eval("coroutine.close(co)"), "closed|true");
}

/// Garbage does not stay until a plugin does something again.
#[test]
fn garbage_is_collected() {
    let mut t = with(
        "lua-garbage",
        r#"
        remex.app_command("waste", function()
          -- Only the editor does it now.
          collectgarbage("stop")
          for i = 1, 100 do local s = ("x"):rep(100000) .. i end
          setmetatable({}, { __gc = function() print(remex.active_window() ~= nil) end })
        end)
        remex.app_command("used", function() print(collectgarbage("count") < 1000) end)
        "#,
    );
    run(&mut t, "waste", "null");
    run(&mut t, "used", "null");
    assert_eq!(t.app.console, ["false"]);
    until_said(&mut t, "true");
    // The rest is in later slices, and then nothing is left to do.
    assert!(t.until(|app| app.next_timer().is_none()));
    run(&mut t, "used", "null");
    assert_eq!(t.app.console, ["false", "true", "true"]);
}

fn until_said(t: &mut Test, what: &str) {
    let said = |t: &Test| t.app.console.iter().any(|l| l.contains(what));
    let begin = Instant::now();
    while !said(t) {
        assert!(begin.elapsed() < Duration::from_secs(10), "no “{what}” in {:?}", t.app.console);
        t.app.wait(Duration::from_millis(20));
    }
}

/// Is there still a process with this number?
fn runs(pid: &str) -> bool {
    let out = std::process::Command::new("/bin/ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

fn until_gone(pid: &str) {
    gone_within(pid, Duration::from_secs(5));
}

fn gone_within(pid: &str, limit: Duration) {
    let begin = Instant::now();
    while runs(pid) {
        assert!(begin.elapsed() < limit, "{pid} still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn programs_that_keep_running() {
    let mut t = with(
        "lua-start",
        r#"
        local p, bytes
        remex.app_command("cat", function()
          bytes = {}
          p = remex.start({ "/bin/cat" }, {
            on_output = function(b)
              bytes[#bytes + 1] = b
              print("got " .. #table.concat(bytes))
            end,
            on_exit = function(code, problem)
              local all = table.concat(bytes)
              print("ended", code, problem, #all, all:sub(1, 5) == "a\0\xff\xc3b", p:is_running(), p:write("x"))
            end,
          })
          print(p:write("a\0\xff"), p:write("\xc3b"), p:is_running())
        end)
        remex.app_command("cat_end", function() p:write(("x"):rep(300000)); p:close(); print(p:write("no")) end)
        remex.app_command("fail", function()
          remex.start({ "/no/such/program" }, { on_exit = function(code, problem) print("failed", code, problem) end })
          remex.start("echo oops >&2; exit 3", {
            env = { X = "1" }, cwd = "/",
            on_error = function(b) print("error " .. b) end,
            on_exit = function(code) print("code " .. code) end,
          })
        end)
        "#,
    );
    run(&mut t, "cat", "null");
    until_said(&mut t, "got 5");
    assert_eq!(t.app.console[0], "true\ttrue\ttrue");
    run(&mut t, "cat_end", "null");
    until_said(&mut t, "ended\t0\tnil\t300005\ttrue\tfalse\tfalse");
    assert!(t.app.console.iter().any(|l| l == "false"));
    run(&mut t, "fail", "null");
    until_said(&mut t, "failed\tnil\tNo such file");
    until_said(&mut t, "code 3");
    assert!(t.app.console.iter().any(|l| l == "error oops\n"));
}

const SLEEPER: &str = r#"
    -- One that does not end when it is asked to, with a child of its own.
    remex.app_command("sleeper", function(args)
      local p = remex.start("trap '' TERM; sleep 100 & echo pid $! $$; while true; do sleep 1; done", {
        on_output = function(b) print(b:match("pid.*%d")) end,
        on_exit = function() print("wrong") end,
      })
      -- It never reads this.
      for _ = 1, 100 do
        if not p:write(("x"):rep(1 << 20)) then return print("full") end
      end
    end)
    remex.on("unload", function() print("unloaded") end)
    remex.on("exit", function() print("exit") end)
    remex.set_timeout(function() print("late") end, 1000000)
"#;

fn sleeper(t: &mut Test) -> Vec<String> {
    t.app.console.clear();
    let begin = Instant::now();
    run(t, "sleeper", "null");
    until_said(t, "full");
    // Nobody waits for the program.
    assert!(begin.elapsed() < Duration::from_secs(2));
    until_said(t, "pid ");
    let line = t.app.console.iter().find(|l| l.starts_with("pid ")).unwrap().clone();
    line.split(' ').skip(1).map(str::to_owned).collect()
}

#[test]
fn programs_end_with_their_plugin() {
    let mut t = with("lua-end", SLEEPER);
    let pids = sleeper(&mut t);
    assert!(pids.len() == 2 && pids.iter().all(|p| runs(p)), "{pids:?}");
    // Loaded again,
    let file = t.file("Packages/Tool/tool.lua", SLEEPER);
    t.app.files_changed(&[file]);
    until_said(&mut t, "unloaded");
    pids.iter().for_each(|p| until_gone(p));
    // with all others,
    let pids = sleeper(&mut t);
    t.app.emit(remex_editor::plugin::Event::PackagesChanged);
    until_said(&mut t, "unloaded");
    pids.iter().for_each(|p| until_gone(p));
    // and at the end.
    let pids = sleeper(&mut t);
    t.app.quit();
    assert!(t.app.console.iter().any(|l| l == "exit"));
    // They were killed by now, which the system may need a moment for. Whatever else
    // stops programs would come much later.
    pids.iter().for_each(|p| gone_within(p, Duration::from_millis(500)));
    assert!(!t.app.console.iter().any(|l| l == "wrong"));
}

#[test]
fn programs_are_looked_for() {
    let mut t = with(
        "lua-find",
        r#"
        remex.app_command("find", function(args)
          remex.find_program(args.name, { outside = args.outside }, function(path) print("found " .. tostring(path)) end)
        end)
        "#,
    );
    let mut find = |args: &str| {
        t.app.console.clear();
        run(&mut t, "find", args);
        until_said(&mut t, "found");
        t.app.console.last().unwrap().clone()
    };
    assert!(find(r#"{"name": "sh"}"#).starts_with("found /"));
    assert_eq!(find(r#"{"name": "sh", "outside": ["/"]}"#), "found nil");
    assert_eq!(find(r#"{"name": "./sh"}"#), "found nil");
}

#[test]
fn edits_at_once() {
    let mut t = with(
        "lua-edit",
        r#"
        remex.app_command("edits", function(args)
          remex.set_timeout(function()
            print("done", remex.active_view():edit({
              { { 6, 8 }, "ZWEI" }, { { 0, 3 }, "" }, { 5, "<" }, { remex.region(5), "é" },
            }))
            remex.active_view():edit({ { { 0, 3 }, "x" }, { { 2, 4 }, "y" } })
          end)
        end)
        "#,
    );
    let v = t.open("", "żół 𝒳two three|");
    run(&mut t, "edits", "null");
    until_said(&mut t, "must not overlap");
    assert_eq!(t.app.text(v), " 𝒳<étZWEI three");
    assert_eq!(t.app.console[0], "done\ttrue");
    t.expect(" 𝒳<étZWEI three|");
    run(&mut t, "undo", "null");
    assert_eq!(t.app.text(v), "żół 𝒳two three");
    t.app.buffer_mut(v).read_only = true;
    t.app.console.clear();
    run(&mut t, "edits", "null");
    until_said(&mut t, "done\tfalse");
}

#[test]
fn tabs_in_the_background() {
    let mut t = with(
        "lua-background",
        r#"
        remex.window_command("open_behind", function(window, args)
          local view = window:open_file(args.path, remex.open_flags.background)
          print(view:is_loading(), view:size())
          remex.on("load", function(v) if v == view then print("loaded", v:is_loading(), v:size()) end end)
        end)
        "#,
    );
    let v = t.open("", "shown");
    let mut open = |name: &str, text: &str| {
        let path = t.file(name, text);
        t.app.console.clear();
        run(&mut t, "open_behind", &format!("{{\"path\": \"{}\"}}", path.display()));
        assert_eq!((t.app.focused_view(), t.app.window(t.w).unwrap().active_view()), (Some(v), Some(v)));
        t.app.console[0].clone()
    };
    assert_eq!(open("small.txt", "abc"), "false\t3");
    assert_eq!(open("small.txt", "abc"), "false\t3");
    assert_eq!(open("large.txt", &"x".repeat(9 << 20)), "true\t0");
    until_said(&mut t, "loaded\tfalse\t9437184");
    assert_eq!(t.app.window(t.w).unwrap().tabs().count(), 3);
}

#[test]
fn changes_of_the_text() {
    let mut t = with(
        "lua-text-changes",
        r#"
        -- Changes the text again, which must not confuse who follows it.
        remex.on("modified", function(view)
          local at = view:find("?", 0, remex.find_flags.literal)
          if at then view:replace(at, "!!") end
        end)
        local copy = "one 𝒳two\nthree"
        remex.on("load", function(view) copy = view:text() end)
        remex.on("modified", { changes = true }, function(view, changes)
          for _, c in ipairs(changes) do
            local r = c.region
            local before, after = utf8.offset(copy, r[1] + 1), utf8.offset(copy, r[2] + 1)
            copy = copy:sub(1, before - 1) .. c.text .. copy:sub(after)
            print(r, c.text, c.from.row, c.from.col, c.from.utf16, c.from.utf8, c.to.row, c.to.col)
          end
          print(copy == view:text() and "same" or "other: " .. copy .. "|" .. view:text())
        end)
        "#,
    );
    let v = t.app.new_file(t.w);
    t.app.edit(v, &[(0..0, "one 𝒳two\nthree".into())]);
    t.app.buffer_mut(v).take_changes();
    t.app.select(v, vec![Region::caret(9), Region::caret(17)]);
    run(&mut t, "insert", r#"{"characters": "é"}"#);
    let take = |t: &mut Test| std::mem::take(&mut t.app.console);
    assert_eq!(take(&mut t), ["(14, 14)\té\t1\t5\t5\t5\t1\t5", "(6, 6)\té\t0\t6\t7\t9\t0\t6", "same"]);
    run(&mut t, "undo", "null");
    assert_eq!(take(&mut t), ["(6, 16)\two\nthree\t0\t6\t7\t9\t1\t6", "same"]);
    run(&mut t, "redo", "null");
    run(&mut t, "insert", r#"{"characters": "?"}"#);
    run(&mut t, "delete_word", r#"{"forward": false}"#);
    run(&mut t, "insert", r#"{"characters": "a\nb"}"#);
    run(&mut t, "select_all", "null");
    run(&mut t, "upper_case", "null");
    for _ in 0..6 {
        run(&mut t, "undo", "null");
    }
    for _ in 0..6 {
        run(&mut t, "redo", "null");
    }
    let said = take(&mut t);
    assert!(said.iter().filter(|l| *l == "same").count() > 12, "{said:?}");
    assert!(!said.iter().any(|l| l.starts_with("other")), "{said:?}");
    // Another program changes the file.
    let file = t.file("a.txt", "one\ntwo\n");
    t.app.open_file(t.w, &file, Default::default()).unwrap();
    t.file("a.txt", "one\n2\ntwo\n");
    take(&mut t);
    t.app.files_changed(&[file]);
    assert_eq!(take(&mut t), ["(4, 4)\t2\n\t1\t0\t0\t0\t1\t0", "same"]);
}

#[test]
fn several_changes_and_tables() {
    let mut t = with(
        "lua-table",
        r#"
        remex.text_command("change", function(view)
          print(view:edit { { remex.region(5, 6), "\t" }, { remex.region(0, 1), "ää" }, { remex.region(1), "+" } })
        end)
        remex.text_command("clash", function(view)
          view:edit { { remex.region(0, 3), "" }, { remex.region(2, 4), "" } }
        end)
        remex.text_command("table", function(view)
          view:set_columns { separator = ",", quote = '"', widths = { 3, 2.5 }, right = { 2 }, gap = 2,
            plain = { { remex.region(4, 6), 2 } } }
        end)
        remex.text_command("wider", function(view) view:set_columns { widths = { 9 } } end)
        remex.text_command("no_table", function(view) view:set_columns() end)
        remex.text_command("hide", function(view)
          view:hide_lines { remex.region(3), remex.region(5, 8) }
          for _, r in ipairs(view:hidden_lines()) do print(r) end
        end)
        remex.text_command("show", function(view) view:hide_lines {} end)
        "#,
    );
    let v = t.open("", "żó\nab\ncd\nef|");
    t.app.view_mut(v).settings.set("translate_tabs_to_spaces", Value::Bool(true));
    run(&mut t, "change", "null");
    t.expect("ää+ó\nab\tcd\nef|");
    t.app.buffer_mut(v).read_only = true;
    run(&mut t, "change", "null");
    t.app.buffer_mut(v).read_only = false;
    t.expect("ää+ó\nab\tcd\nef|");
    assert_eq!(t.app.console, ["true", "false"]);
    run(&mut t, "undo", "null");
    run(&mut t, "clash", "null");
    t.expect("żó\nab\ncd\nef|");
    assert!(t.app.console.iter().any(|l| l.contains("must not overlap")), "{:?}", t.app.console);
    run(&mut t, "table", "null");
    let c = t.app.view(v).columns().unwrap();
    assert_eq!((c.separator, c.quote, c.gap), (b',', Some(b'"'), 2.0));
    assert_eq!((&c.widths[..], &c.right[..]), (&[3.0, 2.5][..], &[1][..]));
    assert_eq!(c.plain, [(6..8, 1)]);
    let wider = remex_editor::layout::Columns { widths: vec![9.0], ..c.clone() };
    run(&mut t, "wider", "null");
    assert_eq!(t.app.view(v).columns(), Some(&wider));
    run(&mut t, "no_table", "null");
    assert!(t.app.view(v).columns().is_none());
    t.app.console.clear();
    run(&mut t, "hide", "null");
    assert_eq!(t.app.console, ["(3, 9)"]);
    assert_eq!(t.app.view(v).row_count(), 2);
    run(&mut t, "show", "null");
    assert_eq!(t.app.view(v).row_count(), 4);
}

/// Thousands of changes at once reach plugins as one.
#[test]
fn many_changes_of_the_text() {
    let mut t = with(
        "lua-many",
        r#"
        remex.text_command("columns", function(view)
          local all = {}
          for row = 0, view:rowcol(view:size()) - 1 do all[#all + 1] = { remex.region(row * 4 + 1, row * 4 + 2), "é" } end
          view:edit(all)
        end)
        remex.on("modified", { changes = true }, function(_, changes)
          local c = changes[1]
          print(#changes, c.region, #c.text, c.from.row, c.to.row, c.to.col)
        end)
        "#,
    );
    let rows = 5000;
    let v = t.open("", &"a,b\n".repeat(rows));
    t.app.buffer_mut(v).take_changes();
    run(&mut t, "columns", "null");
    assert_eq!(t.app.text(v), "aéb\n".repeat(rows));
    assert_eq!(t.app.console, ["1\t(1, 19998)\t24997\t0\t4999\t2"]);
}
