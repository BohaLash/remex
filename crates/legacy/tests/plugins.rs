//! Runs plugins for Sublime Text against an editor without a screen. Any
//! Python will do for that; without one the tests are skipped.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::{Value, json, map};
use remex_editor::Effect;
use remex_editor::keymap::{Condition, Op};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

struct Legacy {
    t: Test,
    host: Rc<remex_legacy::Host>,
}

fn python() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("REMEX_PYTHON") {
        return Some(p.into());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("python3")).find(|p| p.is_file())
}

fn with(name: &str, code: &str) -> Option<Legacy> {
    let Some(python) = python() else {
        eprintln!("skipped, as there is no Python");
        return None;
    };
    let mut t = Test::new(name);
    t.file("Packages/Tool/tool.py", code);
    t.file("Packages/Tool/lib/helper.py", "NAME = 'helper'");
    t.app.reload_packages();
    let host = remex_legacy::install(&mut t.app);
    host.use_python(python);
    let mut l = Legacy { t, host };
    l.until("the plugin loads", |l| !l.host.loaded().is_empty() || l.said("did not load"));
    assert!(!l.said("did not load"), "{:?}", l.t.app.console);
    Some(l)
}

impl Legacy {
    fn until(&mut self, what: &str, f: impl Fn(&Legacy) -> bool) {
        let begin = Instant::now();
        while !f(self) {
            assert!(begin.elapsed() < Duration::from_secs(15), "{what}: {:?}", self.t.app.console);
            self.t.settle();
        }
    }

    fn said(&self, text: &str) -> bool {
        self.t.app.console.iter().any(|l| l.contains(text))
    }

    fn run(&mut self, name: &str, args: &str) {
        let args = json::parse(args).unwrap();
        assert!(self.t.app.run(name, &args), "{name} is unknown: {:?}", self.t.app.console);
    }
}

#[test]
fn commands() {
    let Some(mut l) = with(
        "py-commands",
        r#"
import sublime, sublime_plugin

class ShoutLoudCommand(sublime_plugin.TextCommand):
    def run(self, edit, mark="!"):
        for r in self.view.sel():
            self.view.replace(edit, r, self.view.substr(r).upper() + mark)
        self.view.insert(edit, 0, "é")
        self.view.run_command("inner", {"n": 3})
        self.view.sel().clear()
        self.view.sel().add(sublime.Region(1, 2))

class InnerCommand(sublime_plugin.TextCommand):
    def run(self, edit, n):
        self.view.insert(edit, self.view.size(), "." * n)
        # What a command stores is still there the next time.
        self.runs = getattr(self, "runs", 0) + 1
        print("runs", self.view.id(), self.runs)

class PickCommand(sublime_plugin.WindowCommand):
    def run(self):
        self.window.show_quick_panel(["a", sublime.QuickPanelItem("b", "more")], self.done)
    def done(self, i):
        print("picked", i)
    def is_enabled(self, off=False):
        return not off
"#,
    ) else {
        return;
    };
    let v = l.t.open("", "one «two» three");
    l.run("shout_loud", r#"{"mark": "?"}"#);
    assert_eq!(l.t.shown(), "é«o»ne TWO? three...");
    l.run("undo", "null");
    assert_eq!(l.t.app.text(v), "one two three");
    l.run("inner", r#"{"n": 0}"#);
    let other = l.t.open("", "|");
    l.run("inner", r#"{"n": 0}"#);
    l.until("both ran", |l| l.said(&format!("runs {} 1", other.0)));
    assert!(l.said(&format!("runs {} 2", v.0)), "{:?}", l.t.app.console);
    l.run("pick", "null");
    l.run("move_selection", r#"{"by": 1}"#);
    l.run("select", "null");
    l.until("the choice arrives", |l| l.said("picked 1"));
    assert!(l.t.app.is_enabled("pick", &Value::Null));
    assert!(!l.t.app.is_enabled("pick", &map! { "off" => true }.into()));
    assert_eq!(l.t.app.command_label("pick"), Some("legacy"));
}

#[test]
fn listeners() {
    let Some(mut l) = with(
        "py-listeners",
        r#"
import sublime, sublime_plugin

class Listener(sublime_plugin.EventListener):
    def on_modified(self, view):
        view.set_status("size", str(view.size()))
    def on_modified_async(self, view):
        print("async", view.size())
    def on_pre_save(self, view):
        view.run_command("append", {"characters": "saved"})
    def on_query_context(self, view, key, operator, operand, match_all):
        if key == "tool_ready":
            return operand if operator == sublime.OP_EQUAL else not operand
    def on_query_completions(self, view, prefix, locations):
        return [sublime.CompletionItem("hello_py", completion="hello()"), ("other\tnote", "o$0")]
    def on_text_command(self, view, name, args):
        if name == "left_delete":
            return ("insert", {"characters": "<"})

class Viewer(sublime_plugin.ViewEventListener):
    @classmethod
    def is_applicable(cls, settings):
        return settings.get("syntax", "").endswith("Plain text.tmLanguage")
    def on_post_save(self):
        print("viewer", self.view.file_name().rsplit("/")[-1])

class Changes(sublime_plugin.TextChangeListener):
    def on_text_changed(self, changes):
        for c in changes:
            print("change", c.a.pt, c.a.row, c.b.pt, repr(c.str))
"#,
    ) else {
        return;
    };
    let file = l.t.file("a.txt", "");
    let v = l.t.app.open_file(l.t.w, &file, Default::default()).unwrap();
    l.t.settle();
    l.t.type_("he");
    l.until("the text is followed", |l| l.said("async 2") && l.said("change 1 0 1 'e'"));
    l.until("the status is set", |l| l.t.app.view(v).status.get("size").is_some_and(|s| s == "2"));
    l.t.app.save(v);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hesaved");
    l.until("the view listener is called", |l| l.said("viewer a.txt"));
    let mut c =
        Condition { key: "tool_ready".into(), op: Op::Equal, operand: Value::Bool(true), match_all: false };
    assert!(l.t.app.check(&c));
    c.op = Op::NotEqual;
    assert!(!l.t.app.check(&c));
    l.t.app.run("undo", &Value::Null);
    l.run("auto_complete", "null");
    l.until("completions arrive", |l| l.t.app.completions.shown.iter().any(|c| c.item.contents == "hello()"));
    l.run("left_delete", "null");
    assert_eq!(l.t.app.text(v), "he<");
}

/// What the language server package needs, among others.
#[test]
fn listeners_and_libraries_of_others() {
    let Some(mut l) = with(
        "py-libraries",
        r##"
import os, certifi, sublime, sublime_plugin
from Default.exec import AsyncProcess, ProcessListener
from Default.side_bar import RenamePathCommand
from sublime_types import Point, Value

class Changes(sublime_plugin.TextChangeListener):
    known = {}
    def attach(self, buffer):
        super().attach(buffer)
        self.known[buffer.id()] = self
    def on_text_changed(self, changes):
        print("changed", [c.str for c in changes], self.is_attached())

class Output(ProcessListener):
    def on_data(self, proc, data):
        print("data", data.strip())
    def on_finished(self, proc):
        print("finished", proc.exit_code(), proc.poll())

class AskCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        print("attached", self.view.buffer().id() in Changes.known, os.path.isfile(certifi.where()))
        a, b = self.view.style_for_scope("comment"), self.view.style_for_scope("string")
        print("places", a["source_line"] > 0, a["source_line"] != b["source_line"], a["source_file"])
        print("background", "background" in a)
        AsyncProcess(None, "echo $WHAT; exit 3", {"WHAT": "héllo"}, Output()).start()
"##,
    ) else {
        return;
    };
    l.t.open("", "one|");
    l.t.type_("x");
    l.until("the change is heard", |l| l.said("'x'] True"));
    l.run("ask", "null");
    l.until("the process ends", |l| l.said("finished 3 False"));
    for text in ["attached True True", "places True True Packages/", "background False", "data héllo"] {
        assert!(l.said(text), "{text}: {:?}", l.t.app.console);
    }
}

/// Completions as a language server gives them: late, in an order of their
/// own, and with a command that puts them into the text.
#[test]
fn completions_with_commands() {
    let Some(mut l) = with(
        "py-complete",
        r#"
import sublime, sublime_plugin

class PutCommand(sublime_plugin.TextCommand):
    def run(self, edit, text):
        self.view.run_command("insert", {"characters": text})

class OnlyOnceCommand(sublime_plugin.ApplicationCommand):
    def run(self):
        Late.flags = 0

class Late(sublime_plugin.EventListener):
    asked, flags = 0, sublime.DYNAMIC_COMPLETIONS
    def on_query_completions(self, view, prefix, locations):
        Late.asked += 1
        print("asked", Late.asked, prefix)
        found = sublime.CompletionList()
        def answer():
            items = [
                sublime.CompletionItem.command_completion(name, "put", {"text": name.upper()}, details=details)
                for name, details in (("zebra", ""), ("zeal", "<a href='subl:more'>More</a> | <b>int</b>"))
            ]
            items[1].flags = sublime.COMPLETION_FLAG_KEEP_PREFIX
            found.set_completions(items, sublime.INHIBIT_WORD_COMPLETIONS | sublime.INHIBIT_REORDER | Late.flags)
        sublime.set_timeout_async(answer, 30)
        return found
"#,
    ) else {
        return;
    };
    let v = l.t.open("", "zealous zoo |");
    let shown = |l: &Legacy| -> Vec<String> {
        l.t.app.completions.shown.iter().map(|c| c.item.trigger.clone()).collect()
    };
    l.t.type_("z");
    l.run("auto_complete", "null");
    l.until("they arrive", |l| shown(l) == ["zebra", "zeal"]);
    assert_eq!(l.t.app.completions.shown[1].item.details, "int");
    l.t.type_("e");
    l.until("it is asked again", |l| l.said("asked 2 ze") && shown(l) == ["zebra", "zeal"]);
    l.run("commit_completion", "null");
    l.until("the command ran", |l| l.t.app.text(v) == "zealous zoo ZEBRA");
    assert!(!l.t.app.completions.is_visible(v));
    l.t.type_(" z");
    l.run("auto_complete", "null");
    l.until("they arrive again", |l| shown(l).len() == 2);
    l.run("auto_complete_move", r#"{"by": 1}"#);
    l.run("commit_completion", "null");
    l.until("the word stays", |l| l.t.app.text(v) == "zealous zoo ZEBRA zZEAL");
    // Without a second question, what was typed since the first one goes.
    l.run("only_once", "null");
    l.t.type_(" z");
    l.run("auto_complete", "null");
    l.until("they arrive once more", |l| shown(l).len() == 2);
    l.t.type_("eal");
    assert_eq!(shown(&l), ["zeal"]);
    l.run("commit_completion", "null");
    l.until("some of the word stays", |l| l.t.app.text(v) == "zealous zoo ZEBRA zZEAL zZEAL");
}

#[test]
fn phantoms() {
    let Some(mut l) = with(
        "py-phantoms",
        r#"
import sublime, sublime_plugin
from sublime import Phantom, PhantomSet, Region

class HintCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        v = self.view
        self.set = PhantomSet(v, "hints")
        first = Phantom(Region(1, 2), "<a href='a&amp;b'>go</a>", sublime.LAYOUT_BELOW, lambda h: print("went", h))
        self.set.update([first])
        one = v.add_phantom("own", Region(3), "one")
        two = v.add_phantom("own", Region(4), "two")
        v.insert(edit, 0, "123")
        print("moved", v.query_phantom(first.id), v.query_phantoms([two, one]))
        # Those that are kept stay where the edit moved them.
        self.set.update([first, Phantom(Region(0), "more")])
        v.erase_phantom_by_id(one)
        print("left", v.query_phantoms([one, two, first.id]))
"#,
    ) else {
        return;
    };
    let v = l.t.open("", "a żółw|");
    l.run("hint", "null");
    l.until("it is done", |l| l.said("left"));
    assert!(l.said("moved [Region(4, 5)] [Region(7, 7), Region(6, 6)]"), "{:?}", l.t.app.console);
    assert!(l.said("left [Region(-1, -1), Region(7, 7), Region(4, 5)]"), "{:?}", l.t.app.console);
    let list = l.t.app.view(v).phantoms().to_vec();
    assert_eq!(
        list.iter().map(|p| &*p.html).collect::<Vec<_>>(),
        ["more", "<a href='a&amp;b'>go</a>", "two"]
    );
    list[1].on_navigate.clone().unwrap()(&mut l.t.app, list[1].id, "a&b");
    l.until("the link arrives", |l| l.said("went a&b"));
}

#[test]
fn dialogs_settings_and_threads() {
    let Some(mut l) = with(
        "py-dialogs",
        r#"
import sublime, sublime_plugin, threading
from .lib import helper

def plugin_loaded():
    s = sublime.load_settings("Tool.sublime-settings")
    s.add_on_change("x", lambda: print("now", s.get("level")))
    print("level", s.get("level", 1), helper.NAME)

class AskCommand(sublime_plugin.ApplicationCommand):
    def run(self):
        print("answer", sublime.ok_cancel_dialog("Sure?", "Yes"))

class WorkCommand(sublime_plugin.WindowCommand):
    def run(self):
        view = self.window.active_view()
        def work():
            print("thread", view.substr(sublime.Region(0, 3)))
            view.run_command("insert", {"characters": "T"})
            sublime.set_timeout(lambda: print("main", view.size()), 1)
        threading.Thread(target=work).start()

class SaveCommand(sublime_plugin.ApplicationCommand):
    def run(self):
        sublime.load_settings("Tool.sublime-settings").set("level", 7)
        sublime.save_settings("Tool.sublime-settings")
"#,
    ) else {
        return;
    };
    l.until("plugin_loaded is called", |l| l.said("level 1 helper"));
    let v = l.t.open("", "abcdef|");
    l.run("ask", "null");
    // The editor goes on while the plugin waits for the answer.
    l.t.type_("x");
    assert_eq!(l.t.app.text(v), "abcdefx");
    let ask = l.t.app.effects.iter().position(|e| matches!(e, Effect::Ask(..))).unwrap();
    let Effect::Ask(_, _, done) = l.t.app.effects.remove(ask) else { unreachable!() };
    done(&mut l.t.app, 0);
    l.until("the answer arrives", |l| l.said("answer True"));
    l.run("work", "null");
    l.until("the thread is done", |l| l.said("thread abc") && l.said("main 8"));
    assert_eq!(l.t.app.text(v), "abcdefxT");
    l.run("save", "null");
}

/// Packages can also be archives, with folders that have no `__init__.py`.
#[test]
fn archives() {
    let Some(python) = python() else { return };
    let mut t = Test::new("py-archives");
    let folder = t.home.join("Installed Packages");
    std::fs::create_dir_all(&folder).unwrap();
    let pack = r#"
import zipfile
z = zipfile.ZipFile("Packed.sublime-package", "w")
z.writestr("main.py", """
import sublime, pkgutil
from .lib.deep import tool
from .pack import NAME
print(__package__, tool.PLACE, NAME, pkgutil.get_data("Packed.pack", "data.txt"))
print(sublime.load_resource("Packages/Packed/pack/data.txt"))
""")
z.writestr("lib/deep/tool.py", "from ...pack import NAME\nPLACE = __package__")
z.writestr("pack/__init__.py", "NAME = 'é'")
z.writestr("pack/data.txt", "data")
z.close()
"#;
    let ok = std::process::Command::new(&python).args(["-c", pack]).current_dir(&folder).status().unwrap();
    assert!(ok.success());
    t.app.reload_packages();
    let host = remex_legacy::install(&mut t.app);
    host.use_python(python);
    let mut l = Legacy { t, host };
    l.until("the archive loads", |l| l.said("Packed Packed.lib.deep é b'data'"));
    l.until("the resource is read", |l| l.t.app.console.iter().any(|c| c == "data"));
}

#[test]
fn problems() {
    let Some(mut l) = with(
        "py-problems",
        r#"
import sublime, sublime_plugin, os

class BadCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        raise RuntimeError("oh no")

class DieCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        self.view.set_status("tool", "alive")
        self.view.add_phantom("tool", sublime.Region(0), "alive")
        os._exit(1)
"#,
    ) else {
        return;
    };
    let v = l.t.open("", "|");
    l.run("bad", "null");
    l.until("the error is shown", |l| l.said("oh no") && l.said("tool.py"));
    // The editor survives the end of Python, and starts it again.
    l.run("die", "null");
    l.t.type_("fine");
    assert_eq!(l.t.app.text(v), "fine");
    l.until("it is back", |l| l.said("starts again") && !l.host.loaded().is_empty());
    // Nothing is left of what plugins showed.
    assert!(l.t.app.view(v).status.is_empty() && l.t.app.view(v).phantoms().is_empty());
    // It gives up if that happens again and again.
    l.run("die", "null");
    let again = |l: &Legacy| l.t.app.console.iter().filter(|c| c.contains("starts again")).count() == 2;
    l.until("it is back again", |l| again(l) && !l.host.loaded().is_empty());
    l.run("die", "null");
    l.until("the end is noticed", |l| l.said("keeps ending") && !l.host.is_running());
    l.run("restart_legacy_plugins", "null");
    l.until("it is back", |l| !l.host.loaded().is_empty());
    // The process before it does not end the new one.
    l.run("restart_legacy_plugins", "null");
    l.until("it is back", |l| !l.host.loaded().is_empty());
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_millis(300) {
        l.t.settle();
    }
    assert!(l.host.is_running());
}

/// Some plugins, like Debugger, run asyncio on the timeouts of the editor.
#[test]
fn own_event_loop() {
    let code = r#"
import asyncio, sublime

class Loop(asyncio.BaseEventLoop):
    def is_running(self):
        return True
    def is_closed(self):
        return False
    def get_debug(self):
        return False
    def call_soon(self, callback, *args, context=None):
        sublime.set_timeout(lambda: callback(*args), 0)
    def call_soon_threadsafe(self, callback, *args, context=None):
        sublime.set_timeout(lambda: callback(*args), 0)
    def call_later(self, delay, callback, *args, context=None):
        sublime.set_timeout(lambda: callback(*args), delay * 1000)

loop = Loop()

async def one(n):
    future = loop.create_future()
    loop.call_later(0.01, future.set_result, n)
    return await future

async def all():
    print("gathered", await asyncio.gather(one(1), one(2), loop=loop))
    done, _ = await asyncio.wait([one(3)], loop=loop)
    print("waited", [t.result() for t in done])

def plugin_loaded():
    asyncio.ensure_future(all(), loop=loop)
    asyncio.gather(one(4), loop=loop).add_done_callback(lambda f: print("outside", f.result()))
"#;
    let Some(mut l) = with("py-loop", code) else { return };
    l.until("tasks run", |l| l.said("waited [3]") && l.said("outside [4]"));
    assert!(l.said("gathered [1, 2]"), "{:?}", l.t.app.console);
}

/// Documents in tabs, outputs with an input, and the listeners of views,
/// which LSP looks at.
#[test]
fn sheets_and_panels() {
    let code = r#"
import sublime, sublime_plugin

class Own(sublime_plugin.ViewEventListener):
    def on_activated(self):
        print("own", self.view.name())

class Every(sublime_plugin.EventListener):
    def on_activated(self, view):
        print("every", view.name())
    def on_window_command(self, window, name, args):
        print("command", name)

class SheetCommand(sublime_plugin.WindowCommand):
    def run(self):
        w = self.window
        v = w.active_view()
        v.set_name("text")
        found = sublime_plugin.find_view_event_listener(v, Own)
        print("listener", found.view == v, sublime_plugin.view_event_listeners[v.id()] == [found])
        sheet = w.new_html_sheet("Doc", "<b>bold</b>")
        print("kinds", [type(s).__name__ for s in w.sheets()], len(w.views()), w.active_view(), sheet.view())
        print("place", sheet.name(), w.get_sheet_index(sheet), w.num_sheets_in_group(0), w.num_views_in_group(0))
        preview = w.new_html_sheet("Preview", "", sublime.TRANSIENT)
        print("preview", preview.is_transient(), len(w.sheets()), len(w.sheets(include_transient=True)))
        w.focus_view(v)
        w.focus_sheet(sheet)

class TalkCommand(sublime_plugin.WindowCommand):
    def run(self):
        out, field = self.window.create_io_panel("talk", lambda text: out.run_command("append", {"characters": text + "!"}))
        assert self.window.find_io_panel("talk") == (out, field)
        self.window.run_command("show_panel", {"panel": "output.talk"})

class UnitsCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        self.view.insert(edit, 0, "a\U0001f600b\nx.c:3: bad\n")
        self.view.settings().set("result_file_regex", r"^([^:]+):(\d+):(\d+)?:? (.*)$")
        print("units", self.view.utf8_code_units(2), self.view.utf16_code_units(2), self.view.utf16_code_units())
        print("results", self.view.find_all_results_with_text())
"#;
    let Some(mut l) = with("py-sheets", code) else { return };
    l.t.open("", "|");
    l.run("sheet", "null");
    for line in [
        "listener True True",
        "kinds ['TextSheet', 'HtmlSheet'] 1 None None",
        "place Doc (0, 1) 2 1",
        "preview True 2 3",
    ] {
        assert!(l.said(line), "{line}: {:?}", l.t.app.console);
    }
    let page = l.t.app.focused_view().unwrap();
    assert!(l.t.app.is_page(page));
    // Nobody hears about it, and commands for text do nothing.
    assert!(!l.said("every Doc") && !l.said("own Doc"));
    l.run("insert", r#"{"characters": "x"}"#);
    l.run("save", "null");
    assert!(l.t.app.effects.iter().all(|e| !matches!(e, remex_editor::Effect::Dialog(..))));
    assert_eq!(l.t.app.text(page), "");
    l.run("close", "null");
    l.t.open("", "|");
    l.run("units", "null");
    assert!(l.said("units 5 3 16") && l.said("results [('x.c', 3, 0, 'bad')]"), "{:?}", l.t.app.console);

    l.run("talk", "null");
    l.t.type_("hi");
    l.t.keys("enter");
    let out = l.t.app.window(l.t.w).unwrap().widgets["output.talk"];
    l.until("the answer arrives", |l| l.t.app.text(out) == "hi!");
    l.t.keys("up");
    assert_eq!(l.t.app.text(l.t.app.focused_view().unwrap()), "hi");
}

/// Plugins hear about the views that were there before them.
#[test]
fn views_from_before() {
    let Some(python) = python() else { return };
    let mut t = Test::new("py-before");
    let code = r#"
import sublime_plugin

def plugin_loaded():
    print("loaded")

class First(sublime_plugin.EventListener):
    def on_init(self, views):
        print("init", [v.substr(v.line(0)) for v in views])
    def on_activated(self, view):
        print("activated", view.substr(view.line(0)))

class Second(sublime_plugin.ViewEventListener):
    def on_activated_async(self):
        print("own", self.view.substr(self.view.line(0)))
"#;
    t.file("Packages/Tool/tool.py", code);
    t.open("", "one|");
    t.open("", "two|");
    t.app.reload_packages();
    let host = remex_legacy::install(&mut t.app);
    host.use_python(python);
    let mut l = Legacy { t, host };
    l.until("all are told", |l| l.said("own two") && l.said("activated two"));
    let said: Vec<&str> =
        l.t.app.console.iter().map(|c| c.as_str()).filter(|c| !c.starts_with("own")).collect();
    assert_eq!(said, ["loaded", "init ['one', 'two']", "activated two"]);
}

/// The editor does not wait long, and only once.
#[test]
fn slow_plugins() {
    let Some(mut l) = with(
        "py-slow",
        r#"
import sublime_plugin, time

class SlowCommand(sublime_plugin.TextCommand):
    def run(self, edit, text):
        time.sleep(2.6)
        self.view.insert(edit, 0, text)
        self.view.insert(edit, 0, "<")
        print("slow", text)

class QuickCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        print("quick")

class Keys(sublime_plugin.EventListener):
    def on_query_context(self, view, key, operator, operand, match_all):
        return key == "yes"
"#,
    ) else {
        return;
    };
    let v = l.t.open("", "a|");
    let busy = |l: &Legacy| l.t.app.plugins.status.as_deref() == Some("legacy plugins are busy");
    let begin = Instant::now();
    l.run("slow", r#"{"text": "1"}"#);
    assert!(begin.elapsed() < Duration::from_millis(2500) && busy(&l));
    // Until it is done, nothing else waits.
    let begin = Instant::now();
    l.run("quick", "null");
    assert!(begin.elapsed() < Duration::from_millis(100) && !l.said("quick"));
    // Its result still arrives, if the text is the same.
    l.until("the slow one is done", |l| l.said("slow 1") && l.said("quick"));
    assert_eq!(l.t.app.text(v), "<1a");
    l.until("it is not busy", |l| !busy(l));
    // Otherwise what was typed is not touched.
    l.run("slow", r#"{"text": "2"}"#);
    l.t.type_("b");
    l.until("the slow one fails", |l| l.said("the text has changed"));
    assert_eq!(l.t.app.text(v), "<1ab");
}

/// Downloads the real thing: `REMEX_INSTALL_TO=folder cargo test -- --ignored`.
#[test]
#[ignore = "needs the network"]
fn installs() {
    let folder = PathBuf::from(std::env::var_os("REMEX_INSTALL_TO").expect("a folder"));
    remex_legacy::install::fetch(&folder).unwrap();
    let python = folder.join("python/bin/python3");
    let out = std::process::Command::new(python).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Python 3.14.11");
    assert!(!folder.join("new").exists());
}
