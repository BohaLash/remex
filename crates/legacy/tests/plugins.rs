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
    def description(self, off=False):
        return "Pick Nothing" if off else "Pick One"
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
    // Menus without a caption ask for it.
    assert_eq!(l.t.app.caption("pick", &Value::Null).as_deref(), Some("Pick One"));
    assert_eq!(l.t.app.caption("pick", &map! { "off" => true }.into()).as_deref(), Some("Pick Nothing"));
    assert_eq!(l.t.app.caption("inner", &Value::Null), None);
    assert_eq!(l.t.app.caption("nobody_knows", &Value::Null), None);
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

class Viewer(sublime_plugin.ViewEventListener):
    def on_load(self):
        print("known at once", self.view.buffer().id() in Changes.known)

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
        print("resources", len(sublime.find_resources("")) > 100, sublime.find_resources("/"))
        AsyncProcess(None, "echo $WHAT; exit 3", {"WHAT": "héllo"}, Output()).start()
"##,
    ) else {
        return;
    };
    let file = l.t.file("a.txt", "one");
    l.t.app.open_file(l.t.w, &file, Default::default()).unwrap();
    l.until("the listener is told", |l| l.said("known at once True"));
    l.t.open("", "one|");
    l.t.type_("x");
    l.until("the change is heard", |l| l.said("'x'] True"));
    l.run("ask", "null");
    l.until("the process ends", |l| l.said("finished 3 False"));
    let said = [
        "attached True True",
        "places True True Packages/",
        "background False",
        "data héllo",
        "resources True []",
    ];
    for text in said {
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
from .Pack import NAME
print(__package__, tool.PLACE, NAME, pkgutil.get_data("Packed.pack", "data.txt"))
print(sublime.load_resource("Packages/Packed/pack/data.txt"))
import importlib.resources as r
from .bare import WORD
try: from .bare import old
except ImportError as e: print(WORD, "for another version" in str(e))
with r.as_file(r.files(__package__ + ".pack").joinpath("data.txt")) as f: print("file", f.read_bytes())
""")
z.writestr("lib/deep/tool.py", "from ...pack import NAME\nPLACE = __package__")
z.writestr("pack/__init__.py", "NAME = 'é'")
z.writestr("pack/data.txt", "data")
import importlib.util, marshal
def compiled(text, magic=importlib.util.MAGIC_NUMBER): return magic + bytes(12) + marshal.dumps(compile(text, "x", "exec"))
z.writestr("bare/__init__.pyc", compiled("from .code import WORD"))
z.writestr("bare/code.pyc", compiled("WORD = 'compiled'"))
z.writestr("bare/old.pyc", compiled("", b"1234"))
z.close()
"#;
    let ok = std::process::Command::new(&python).args(["-c", pack]).current_dir(&folder).status().unwrap();
    assert!(ok.success());
    t.app.reload_packages();
    let host = remex_legacy::install(&mut t.app);
    host.use_python(python);
    let mut l = Legacy { t, host };
    l.until("the archive loads", |l| l.said("Packed Packed.lib.deep é b'data'"));
    l.until("compiled modules load", |l| l.said("compiled True"));
    l.until("a file stands for data", |l| l.said("file b'data'"));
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

class Odd(BaseException):
    pass

class OddCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        raise Odd("not usual")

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
    l.run("odd", "null");
    l.until("the odd error is shown", |l| l.said("not usual"));
    assert!(!l.said("starts again"), "{:?}", l.t.app.console);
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

/// A plugin knows a file that it opens before it hears that it is loaded.
#[test]
fn values_and_places() {
    let code = r#"
import collections, sublime, sublime_plugin

mine = {}

class Files(sublime_plugin.EventListener):
    def on_load(self, view):
        print("loaded", mine.get(view.id()))

class LookCommand(sublime_plugin.WindowCommand):
    def run(self, path):
        v = self.window.active_view()
        both = collections.ChainMap({"a": "1"}, {"b": "2"})
        print("chain", sublime.expand_variables("$a $b", both))
        v.settings().set("far", float("inf"))
        print("numbers", v.settings().get("far"), v.settings().get("none", float("nan")))
        frame = v.context_backtrace(13)[0]
        print("trace", frame.context_name, frame.source_file, frame.source_location[0] > 1)
        print("uses", [name for region, name in v.indexed_references()])
        old = sublime.load_settings("Base File.sublime-settings")
        print("old name", old.get("tab_size") == sublime.load_settings("Preferences.sublime-settings").get("tab_size", 0))
        view = self.window.open_file(path)
        mine[view.id()] = "mine"
"#;
    let Some(mut l) = with("py-values", code) else { return };
    let path = l.t.file("other.txt", "text");
    l.t.open("Python", "|x = near(1) # note\n");
    l.run("look", &format!(r#"{{"path": {path:?}}}"#));
    for line in ["chain 1 2", "numbers inf nan", "uses ['near']", "old name True"] {
        assert!(l.said(line), "{line}: {:?}", l.t.app.console);
    }
    let trace = "trace type-hint Packages/Python/Python.sublime-syntax True";
    assert!(l.said(trace), "{:?}", l.t.app.console);
    l.until("the file is loaded", |l| l.said("loaded mine"));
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
    remex_legacy::install::fetch_converter(&folder).unwrap();
    assert!(folder.join("converter/fissix/refactor.py").is_file());
    assert!(!folder.join("new").exists());
}

#[test]
fn commands_have_the_names_that_sublime_text_gives_them() {
    let code = "import Default, sublime_plugin\n\
        class T(sublime_plugin.ApplicationCommand):\n    def run(self): print('ran', self.name())\n\
        class FTPSyncCommand(T): pass\nclass ShowQRCodesCommand(T): pass\nclass XML2JSONCommand(T): pass\n\
        class PEP8Check(T): pass\nclass Foo_BarCommand(T): pass\nclass _PlainCommand(T): pass\n\
        class BuildCommand(Default.exec.ExecCommand): pass\n";
    let Some(l) = with("names", code) else { return };
    let mut names = l.host.commands();
    names.sort();
    names.retain(|n| n != "t");
    assert_eq!(names, ["_plain", "build", "foo_bar", "ftp_sync", "pep8_check", "show_qr_codes", "xml2_json"]);
}

#[test]
fn old_names_and_lists_are_there() {
    let code = "import sublime, sublime_api, sublime_plugin\n\
        def async(**options): return options\n\
        class Await:\n    await = 1\n\
        class HiddenCommand(sublime_plugin.WindowCommand):\n    def run(self): print('hidden ran')\n\
        sublime_plugin.window_command_classes.append(HiddenCommand)\ndel HiddenCommand\n\
        class LookCommand(sublime_plugin.TextCommand):\n    def run(self, edit):\n\
        \x20       print('names', async(async=2), Await().await)\n\
        \x20       print('size', sublime_api.view_size(self.view.id()), sublime_api.view_selection_size(self.view.id()))\n\
        \x20       print('window', sublime_api.view_window(self.view.id()) == self.view.window().id())\n\
        \x20       print('listed', [c.__name__ for c in sublime_plugin.window_command_classes])\n";
    let Some(mut l) = with("older", code) else { return };
    l.t.open("", "abc|");
    l.run("look", "null");
    l.run("hidden", "null");
    for line in ["names {'async': 2} 1", "size 3 1", "window True", "listed ['HiddenCommand']", "hidden ran"]
    {
        l.until(line, |l| l.said(line));
    }
}

#[test]
fn modules_of_older_versions_are_there() {
    let code = "import importlib.abc, re, sublime, sublime_plugin, sys, telnetlib, types\n\
        from html.parser import HTMLParseError\nfrom Default import comment, symbol\n\
        from Default.paragraph import *\nfrom Default.indentation import normed_indentation_pt\n\
        class Old:\n    def find_module(self, name, path=None): return self if name == 'gone_long_ago' else None\n\
        \x20   def load_module(self, name):\n        m = sys.modules[name] = types.ModuleType(name)\n        m.x = 7\n        return m\n\
        sys.meta_path.append(Old())\nimport gone_long_ago\n\
        import cgi, importlib.util, inspect, io, xml.etree.ElementTree as E\nfrom typing.io import TextIO\n\
        class LookCommand(sublime_plugin.TextCommand):\n    def run(self, edit):\n\
        \x20       v = self.view\n\
        \x20       print('found', gone_long_ago.x, re.match('a', 'A', re.L | re.I) is not None, sublime.html.escape('<'))\n\
        \x20       print('part', expand_to_paragraph(v, 4), expand_to_paragraph(v, 3), len(all_paragraphs_intersecting_selection(v, sublime.Region(0, v.size()))))\n\
        \x20       print('more', symbol.symbol_at_point(v, 0), normed_indentation_pt(v, sublime.Region(8, 8)))\n\
        \x20       print('xml', [e.tag for e in E.fromstring('<a><b/></a>').getiterator()], E.SubElement(E.Element('x'), 'y').getchildren())\n\
        \x20       print('call', inspect.formatargspec(*inspect.getfullargspec(lambda a, b=1, *c, d, **e: 0)))\n\
        \x20       print('form', cgi.FieldStorage(io.BytesIO(b'a=1&b=2'), {'content-length': '7'}).getfirst('b'))\n\
        \x20       print('style', sorted({'background', 'caret', 'greenish', 'accent'} & set(v.style())), v.window().select_sheets(iter([v.sheet()])))\n\
        \x20       import collections, imp, string\n        from distutils.versionpredicate import VersionPredicate as P\n\
        \x20       string.digits = ''\n        for name, module in sys.modules.items():\n\
        \x20           if name == 'string': imp.reload(module)\n\
        \x20       print('old', string.digits[:3], P('a (>1.2, <2)').satisfied_by('1.10'), collections.namedtuple('T', 'a', verbose=False)(1).a)\n\
        \x20       v.run_command('wrap_lines')\n";
    let Some(mut l) = with("modules", code) else { return };
    l.t.open("", "aa\n\nbb\n  cc|\n");
    l.run("look", "null");
    for line in [
        "found 7 True &lt;",
        "part (4, 12) (3, 3) 2",
        "more ('aa', []) 1",
        "xml ['a', 'b'] []",
        "call (a, b=1, *c, d, **e)",
        "form 2",
        "old 012 True 1",
        "style ['accent', 'background', 'caret', 'greenish'] None",
    ] {
        l.until(line, |l| l.said(line));
    }
}

#[test]
fn answers_that_loops_wait_for() {
    let code = "import sublime, sublime_plugin\nR = sublime.Region\n\
        class LookCommand(sublime_plugin.TextCommand):\n    def run(self, edit):\n\
        \x20       v, s, heard = self.view, self.view.settings(), []\n\
        \x20       print('empty', bool(R(3)), bool(v.find('zz', 0)), v.find('(', 0), v.find_all('('))\n\
        \x20       print('before', v.line(-1), v.word(-1), v.full_line(R(-2, 1)), v.find_by_class(-1, True, 1))\n\
        \x20       print('after', v.line(9), v.word(9), v.full_line(9), v.expand_by_class(9, 3))\n\
        \x20       def on_change():\n            heard.append(s.get('x'))\n            s.set('x', 1)\n\
        \x20       s.add_on_change('t', on_change)\n        s.set('x', 1)\n        s.set('x', 1)\n        s.erase('y')\n\
        \x20       print('heard', heard)\n\
        class Mine(sublime_plugin.EventListener): pass\n\
        def plugin_loaded(): print('own', [type(p).__name__ for p in plugins])\n";
    let Some(mut l) = with("loops", code) else { return };
    l.t.open("", "ab\ncd|");
    l.run("look", "null");
    for line in [
        "own ['Mine']",
        "empty False False (-1, -1) []",
        "before (-1, 1) (-1, -1) (-2, 3) 0",
        "after (7, 9) (9, 9) (7, 9) (5, 5)",
        "heard [1]",
    ] {
        l.until(line, |l| l.said(line));
    }
}

#[test]
fn builds_and_numbers_with_names() {
    let code = "import re, sublime, sublime_plugin\nfrom Default.exec import ExecCommand\n\
        class MyBuildCommand(ExecCommand):\n\
        \x20   def on_data(self, proc, data):\n        super().on_data(proc, data.upper())\n\
        \x20   def on_finished(self, proc):\n        super().on_finished(proc)\n\
        \x20       print('done', proc.exit_code(), self.output_view.substr(sublime.Region(0, 3)))\n\
        class LookCommand(sublime_plugin.TextCommand):\n    def run(self, edit):\n\
        \x20       F = sublime.RegionFlags\n\
        \x20       print('flags', F['DRAW_EMPTY'] | sublime.HIDDEN, F.HIDDEN.name, sublime.DRAW_OUTLINED + 1, len(sublime.KindId))\n\
        \x20       print('class', self.view.classify(0) & sublime.CLASS_LINE_START, sublime.KIND_TYPE[0])\n\
        \x20       print('regex', re.sub('a', r'\\w', 'xa'), re.match(r'\\Pa', 'Pa') is not None)\n\
        \x20       self.view.window().run_command('my_build', {'cmd': ['echo', 'abc']})\n";
    let Some(mut l) = with("builds", code) else { return };
    l.t.open("", "aa|\n");
    l.run("look", "null");
    for line in ["flags 129 HIDDEN 33 19", "class 64 2", "regex x\\w True", "done 0 ABC"] {
        l.until(line, |l| l.said(line));
    }
}

#[test]
fn projects_cache_and_names() {
    let code = "import os, sublime, sublime_plugin\n\
        class LookCommand(sublime_plugin.WindowCommand):\n    def run(self):\n        w = self.window\n\
        \x20       data = [w.project_data()]\n\
        \x20       for d in ({}, None, {'folders': []}, {'settings': {'tab_size': 7}}):\n\
        \x20           w.set_project_data(d)\n            data.append(w.project_data())\n\
        \x20       print('data', data, w.new_file().settings().get('tab_size'))\n\
        \x20       path = os.path.join(sublime.cache_path(), 'Tool', 'x.json')\n\
        \x20       with open(path, 'w') as f: f.write('1')\n\
        \x20       print('kept', open(path).read())\n\
        \x20       try: open(os.path.join(sublime.packages_path(), 'none', 'x'), 'w')\n\
        \x20       except FileNotFoundError: print('elsewhere not')\n";
    let Some(mut l) = with("projects", code) else { return };
    l.run("look", "null");
    for line in
        ["data [None, {}, None, {'folders': []}, {'settings': {'tab_size': 7}}] 7", "kept 1", "elsewhere not"]
    {
        l.until(line, |l| l.said(line));
    }
}

#[test]
fn closed_views_can_be_read_for_the_last_time() {
    let code = "import sublime, sublime_plugin\n\
        class L(sublime_plugin.EventListener):\n    def on_close(self, v):\n\
        \x20       if v.size(): print('closed', v.is_valid(), v.name(), v.size(), v.settings().get('mine'), v.window())\n\
        \x20       sublime.set_timeout(lambda: print('later', v.is_valid()), 1)\n\
        class LookCommand(sublime_plugin.WindowCommand):\n    def run(self):\n        v = self.window.new_file()\n\
        \x20       v.set_scratch(True)\n        v.set_name('it')\n        v.settings().set('mine', 5)\n\
        \x20       v.run_command('append', {'characters': 'abc'})\n        v.close()\n";
    let Some(mut l) = with("closing", code) else { return };
    l.run("look", "null");
    l.until("the view closes", |l| l.said("closed True it 3 5 None"));
    l.until("it is gone", |l| l.said("later False"));
    let v = l.t.open("", "xy");
    l.t.app.close_view(v);
    assert!(l.said("closed True"), "the editor waits for listeners: {:?}", l.t.app.console);
}

#[test]
fn commands_know_where_the_mouse_is() {
    let code = "import sublime_plugin\n\
        class ClickedCommand(sublime_plugin.TextCommand):\n    def want_event(self): return True\n\
        \x20   def run(self, edit, by, event):\n        at = (event['x'], event['y'])\n\
        \x20       print('at', self.view.window_to_text(at), self.view.text_to_window(4), event['modifier_keys'])\n\
        \x20       self.view.run_command('drag_select', {'event': event, 'by': by})\n\
        class PlainCommand(sublime_plugin.TextCommand):\n    def run(self, edit): print('plain')\n";
    let Some(mut l) = with("mouse", code) else { return };
    let v = l.t.open("", "one two\nthree");
    l.t.app.view_mut(v).origin = (100.0, 50.0);
    let args = r#"{"by": "words", "event": {"x": 151, "y": 51, "modifier_keys": {"alt": true}}}"#;
    l.run("clicked", args);
    l.until("the click", |l| l.t.app.drag_select.is_some());
    l.until("its place", |l| l.said("at 5 (140.0, 50.0) {'alt': True}"));
    let (view, args) = l.t.app.drag_select.take().unwrap();
    assert_eq!((view, args.str("by")), (v, Some("words")));
    l.run("plain", r#"{"event": {}}"#);
    l.until("no event", |l| l.said("plain"));
}

#[test]
fn plugins_can_replace_how_commands_start() {
    let Some(mut l) = with(
        "py-start",
        r#"
import sublime_plugin

class Base(sublime_plugin.TextCommand):
    def run_(self, edit_token, args):
        print("before", sorted(args or {}))
        return super().run_(edit_token, dict(args or {}, token=5))

class ForwardCommand(Base):
    def _run(self): raise Exception("not ours")
    def run(self, edit, token):
        self.view.insert(edit, 0, str(token))

class OnlyCommand(sublime_plugin.TextCommand):
    def run_(self, edit_token, args):
        args = self.filter_args(args)
        edit = self.view.begin_edit(edit_token, self.name(), args)
        try:
            self.view.insert(edit, 0, args["text"])
        finally:
            self.view.end_edit(edit)

class NeverCommand(sublime_plugin.WindowCommand):
    def is_enabled_(self, args): return False

class WhoInputHandler(sublime_plugin.TextInputHandler):
    def want_event(self): return True
    def validate(self, text, event): return "modifier_keys" in event
    def confirm(self, text, event): print("confirmed", text)

class GreetCommand(sublime_plugin.WindowCommand):
    def run(self, who): print("hello", who)
    def input(self, args): return WhoInputHandler()
"#,
    ) else {
        return;
    };
    let v = l.t.open("", "|x");
    l.run("forward", r#"{"event": {}}"#);
    l.until("the event is there", |l| l.said("before ['event']"));
    l.until("both ran", |l| l.t.app.text(v) == "5x");
    l.run("only", r#"{"text": "a", "event": {}}"#);
    l.until("it ran without `run`", |l| l.t.app.text(v) == "a5x");
    assert!(!l.t.app.is_enabled("never", &Value::Null));
    l.run("greet", "null");
    l.until("it asks", |l| l.t.app.window(l.t.w).is_some_and(|w| w.overlay.is_some()));
    l.t.type_("you");
    l.run("select", "null");
    l.until("the answer arrives", |l| l.said("confirmed you") && l.said("hello you"));
}

#[test]
fn small_things_that_packages_rely_on() {
    let code = "import sublime, sublime_plugin\n\
        from Default.paragraph import OldWrapLinesCommand\nfrom Default.profile import profile_text\n\
        class PrefixCommand(OldWrapLinesCommand):\n    def run(self, edit):\n\
        \x20       v = self.view\n        w = v.window()\n\
        \x20       print('prefix', [self.extract_prefix(v.line(sublime.Region(a, b))) for a, b in ((0, 12), (13, 20), (22, 26))])\n\
        \x20       print('groups', w.active_view_in_group(0) == v, w.active_view_in_group(1), w.active_view_in_group(-1))\n\
        \x20       v.settings().set('m', {'z': 1, 'b': {'y': 1, 'c': 2}})\n\
        \x20       print('sorted', v.settings().get('m'), sublime.decode_value('{\"q\": 1, \"d\": 2}'), int(v.classify(-1)))\n\
        \x20       v.replace(edit, sublime.Region(900, 901), 'zz')\n\
        \x20       print('asserts', __debug__, 'Tool.tool' in profile_text(), self.width_in_spaces('\\ta', 4))\n";
    let Some(mut l) = with("small", code) else { return };
    l.t.open("", "  // a\n  // b\n  c\n  d\n\nefg");
    l.run("prefix", "null");
    l.until("all is there", |l| l.said("asserts False True 5"));
    assert!(l.said("prefix ['  // ', '  ', None]"), "{:?}", l.t.app.console);
    assert!(l.said("groups True None None"), "{:?}", l.t.app.console);
    let sorted = "sorted {'b': {'c': 2, 'y': 1}, 'z': 1} {'d': 2, 'q': 1} 3520";
    assert!(l.said(sorted), "{:?}", l.t.app.console);
    assert!(!l.t.shown().contains("zz"));
}

#[test]
fn views_and_panels_change_as_plugins_expect() {
    let code = "import sublime, sublime_plugin\nR = sublime.Region\n\
        class LiveCommand(sublime_plugin.TextCommand):\n    def run(self, edit):\n\
        \x20       v = self.view\n        v.sel().clear()\n        v.sel().add_all([R(0, 1), R(2), R(3, 4)])\n        seen = []\n\
        \x20       for r in v.sel():\n            seen.append((r.a, r.b))\n            v.insert(edit, r.b, '--')\n\
        \x20       print('live', seen, v.substr(R(0, v.size())))\n\
        class GoneCommand(sublime_plugin.WindowCommand):\n    def run(self):\n\
        \x20       w, events = self.window, []\n        v = w.new_file()\n        v.set_scratch(True)\n        v.close()\n\
        \x20       print('gone', v.buffer_id(), v.rowcol(0), v.settings().get('tab_size', 7), v.viewport_position(), v.line(0))\n\
        \x20       u = w.new_file()\n        u.run_command('append', {'characters': 'first\\nsecond'})\n\
        \x20       print('called', [u.name()])\n        u.set_scratch(True)\n        u.close()\n\
        \x20       try: v.window() or w.active_view().replace(None, R(0, 1), None)\n        except TypeError as e: print('wrong', e)\n\
        \x20       n = len(w.views())\n        w.run_command('open_file', {'file': '${nothing}'})\n\
        \x20       w.run_command('new_file_at', {'dirs': ['/tmp']})\n\
        \x20       print('new', len(w.views()) - n, w.active_view().settings().get('default_dir'))\n\
        \x20       p = w.show_input_panel('?', 'ab', None, events.append, None)\n\
        \x20       print('input', events, w.active_panel(), [(r.a, r.b) for r in p.sel()])\n\
        \x20       w.run_command('hide_panel', {'cancel': True})\n        print('hidden', w.active_panel())\n\
        \x20       w.run_command('quick_panel', {'items': [{'caption': 'One', 'command': 'told', 'args': {'n': 1}}]})\n\
        \x20       w.run_command('select')\n\
        class ToldCommand(sublime_plugin.WindowCommand):\n    def run(self, n):\n        print('told', n)\n\
        class BothCommand(sublime_plugin.TextCommand, sublime_plugin.WindowCommand):\n    def run(self, edit):\n        print('both', self.view.size())\n";
    let Some(mut l) = with("live", code) else { return };
    l.t.open("", "abcdef");
    l.run("live", "null");
    l.run("gone", "null");
    l.run("both", "null");
    for line in [
        "both 0",
        "live [(0, 1), (4, 4), (7, 8)] a--b--cd--ef",
        "gone 0 (0, 0) 7 (0.0, 0.0) (0, 0)",
        "called ['']",
        "wrong view.replace: argument 2 must be a string",
        "new 1 /tmp",
        "input ['ab'] input [(2, 2)]",
        "hidden None",
        "told 1",
    ] {
        l.until(line, |l| l.said(line));
    }
}

#[test]
fn new_windows_have_a_view() {
    let code = "import sublime, sublime_plugin\n\
        def show(at):\n    w = sublime.active_window()\n    v = w.active_view()\n\
        \x20   print(at, v and (v.size(), w.get_view_index(v), v.window() == w, v == w.active_view()), len(w.views()), w.active_sheet() is None)\n\
        class NameItCommand(sublime_plugin.TextCommand):\n    def run(self, edit): print('named', self.view.size())\n\
        class LookCommand(sublime_plugin.ApplicationCommand):\n    def run(self):\n\
        \x20       show('before')\n        v = sublime.active_window().active_view()\n\
        \x20       v.window().run_command('name_it')\n\
        \x20       v.run_command('append', {'characters': 'ab'})\n        show('typed')\n\
        \x20       v.window().settings().set('mine', {'a': 1})\n        s = v.window().settings()\n\
        \x20       print('kept', s.get('mine'), s.get('tab_size'))\n\
        \x20       v.set_scratch(True)\n        v.close()\n        show('closed')\n\
        \x20       sublime.run_command('new_window')\n        old = sublime.active_window().active_view()\n\
        \x20       sublime.active_window().new_file()\n        show('new')\n        print('old', old.is_valid())\n";
    let Some(mut l) = with("blank", code) else { return };
    l.run("look", "null");
    for line in [
        "before (0, (0, -1), True, True) 0 False",
        "named 0",
        "typed (2, (0, 0), True, True) 1 False",
        "kept {'a': 1} None",
        "closed None 0 True",
        "new (0, (0, 0), True, True) 1 False",
        "old False",
    ] {
        l.until(line, |l| l.said(line));
    }
}

/// Needs `REMEX_CONVERTER`, the folder with what translates old plugins.
#[test]
fn plugins_for_python_2_are_translated() {
    let (Some(python), Some(converter)) = (python(), std::env::var_os("REMEX_CONVERTER")) else {
        return eprintln!("skipped, as there is no REMEX_CONVERTER");
    };
    let mut t = Test::new("python-2");
    let own = t.home.join("Local/Legacy Plugins/converter");
    std::fs::create_dir_all(&own).unwrap();
    std::os::unix::fs::symlink(PathBuf::from(converter).join("fissix"), own.join("fissix")).unwrap();
    // One that has all in a folder, and one in an archive.
    let old = "import sublime, sublime_plugin, beside\n\
        import HTMLParser, thread\n\
        from urllib import quote\n\
        class OldCommand(sublime_plugin.TextCommand):\n\
        \u{20}   def run(self, edit):\n\
        \ttry:\n\
        \t    raise ValueError, 'no'\n\
        \u{20}       except ValueError, e:\n\
        \t    print 'said', e, `1`, beside.N, u'x', 010, {'a': 1}.has_key('a'), quote(' ')\n";
    t.file("Packages/Old/old.py", old);
    t.file("Packages/Old/beside.py", "N = 5\n");
    let packed = [("old2.py", old.replace("Old", "Packed")), ("beside.py", "N = 6\n".to_owned())];
    let packed: Vec<_> = packed.iter().map(|(n, s)| ((*n).to_owned(), s.clone().into_bytes())).collect();
    let archives = t.home.join("Installed Packages");
    std::fs::create_dir_all(&archives).unwrap();
    std::fs::write(archives.join("Packed.sublime-package"), remex_config::zip::write(&packed)).unwrap();
    // Only what Python cannot read is changed: here a module that is gone,
    // an encoding that is not told, and a name that became a word.
    t.file("Packages/Gone/gone.py", "import UserDict\nprint(UserDict.__name__)\nprint('é'.encode())\n");
    let latin = t.file("Packages/Latin/latin.py", "");
    std::fs::write(latin, b"# \xe7\nprint('latin loads')\n").unwrap();
    let decorated = "def async(f): return f\n@async\ndef g(): return 'decorated'\nprint(g())\n";
    t.file("Packages/Async/named.py", decorated);
    t.file("Packages/New/fine.py", "try:\n    import Queue\nexcept ImportError:\n    print('new way')\n");
    t.file("Packages/Broken/broken.py", "def f(:\n");
    // Text and bytes were the same, and plugins were loaded in their folder.
    let text = "import hashlib, os, subprocess, urllib\n\
        extra = 'extra'\nnames = __import__(extra).NAMES\n\
        x = u'caf\\xe9'.encode('utf-8')\n\
        p = subprocess.Popen(['/bin/cat'], stdin=subprocess.PIPE, stdout=subprocess.PIPE)\n\
        n = 7\nn /= 2\n\
        print 'got', p.communicate(x)[0].decode('utf-8') + '!', hashlib.md5(x).hexdigest()[:4], n, 9 / 2, 9 / 2.0\n\
        print 'in', os.path.basename(os.getcwd()), names, sorted([1, 2], lambda a, b: cmp(b, a))\n\
        try: open('nothing', 'rb')\nexcept (IOError) as (e): print 'not there'\n";
    t.file("Packages/Text2/text.py", text);
    t.file("Packages/Text2/extra.py", "NAMES = ['a']\n");
    t.file(
        "Packages/With.dots/dots.py",
        "import other\nfrom sgmllib import SGMLParser\nimport asynchat, simplejson\n",
    );
    t.file("Packages/With.dots/other.py", "print 'dots', __name__\n");
    t.file("Packages/Runs/runs.py", "print('runs', unicode('x'), map(str, xrange(2))[0])\n");
    // The end of a generator, as it was until Python 3.7.
    let ends = "def pairs(x):\n    'pairs'\n    x = iter(x)\n    while True: yield next(x), next(x)\n\
        def few():\n    yield 1\n    raise StopIteration\n\
        def other():\n    try: next(iter([]))\n    except StopIteration: return 'as before'\n\
        print('ends', list(pairs('abcde')), list(few()), other(), pairs.__doc__)\n";
    t.file("Packages/Ends/ends.py", ends);
    t.app.reload_packages();
    let host = remex_legacy::install(&mut t.app);
    host.use_python(python);
    let mut l = Legacy { t, host };
    l.until("all load", |l| l.host.loaded().len() == 14);
    let translated = |file: &str| {
        let is = |t: &&String| t.starts_with("translated") && t.ends_with(file);
        l.t.app.console.iter().filter(is).count()
    };
    for (file, n) in
        [("/old.py", 1), ("/old2.py", 1), ("gone.py", 1), ("latin.py", 1), ("fine.py", 0), ("named.py", 0)]
    {
        assert_eq!(translated(file), n, "{file}: {:?}", l.t.app.console);
    }
    for text in ["collections", "é", "latin loads", "decorated", "new way", "Broken.broken did not load"] {
        assert!(l.said(text), "{text}: {:?}", l.t.app.console);
    }
    for text in [
        "got café! 0711 3 4 4.5",
        "in Text2 ['a'] [2, 1]",
        "not there",
        "ends [('a', 'b'), ('c', 'd')] [1] as before pairs",
        "runs x 0",
        "dots With\u{2024}dots.other",
    ] {
        assert!(l.said(text), "{text}: {:?}", l.t.app.console);
    }
    l.t.open("", "x");
    l.run("old", "null");
    l.until("it runs", |l| l.said("said no 1 5 x 8 True %20"));
    l.run("packed", "null");
    l.until("it runs", |l| l.said("said no 1 6 x 8 True %20"));
}

/// Rules of Sublime Text that plugins such as NeoVintageous rely on. All
/// values here were read from Sublime Text itself.
#[test]
fn answers_like_sublime_text() {
    let code = r#"
import sublime, sublime_plugin
from sublime import Region

heard = []

class Every(sublime_plugin.EventListener):
    def on_text_command(self, view, name, args):
        heard.append(name)

class SwapCommand(sublime_plugin.TextCommand):
    def run(self, edit, a, b, text):
        self.view.replace(edit, Region(a, b), text)

class AskCommand(sublime_plugin.TextCommand):
    def run(self, edit):
        v = self.view
        def swapped(sel, text):
            v.run_command("select_all"); v.run_command("insert", {"characters": "0123456789"})
            v.sel().clear(); v.sel().add(Region(*sel)); v.run_command("swap", {"a": 3, "b": 6, "text": text})
            return [(r.a, r.b) for r in v.sel()]
        print("swapped", [swapped(s, "abcde")[0] for s in ((3, 3), (4, 4), (3, 6), (6, 3), (3, 7), (2, 4))])
        print("shorter", [swapped(s, "a")[0] for s in ((3, 3), (4, 4), (6, 6), (3, 7))])
        v.run_command("select_all"); v.run_command("insert", {"characters": "ab cd."})
        print("class", [int(v.classify(i)) for i in (0, 6)])
        print("wider", [tuple(v.expand_by_class(Region(*r), 3)) for r in ((0, 2), (3, 4), (2, 3))])
        print("selector", v.match_selector(0, "text.(html|xml)"), v.meta_info("shellVariables", 0))
        v.add_regions("k", [Region(4, 5), Region(3, 2), Region(0, 1), Region(0, 2)])
        print("regions", [(r.a, r.b) for r in v.get_regions("k")])
        print("lines", [tuple(r) for r in v.find_all("^$")])
        s = sublime.load_settings("Preferences.sublime-settings")
        s.set("tab_size", 7); live = [v.settings().get("tab_size")]
        s.erase("tab_size")
        print("live", live, v.settings().get("tab_size"), s.get("tab_size"))
        print("outside", v.find_by_class(-1, True, 2), v.find_by_class(99, False, 1), v.extract_scope(-1))
        del heard[:]
        v.run_command("move", {"by": "characters", "forward": True})
        quiet = list(heard)
        v.window().run_command("move", {"by": "characters", "forward": True})
        print("heard", quiet, heard)
"#;
    let Some(mut l) = with("py-answers", code) else { return };
    l.t.open("", "|");
    l.run("ask", "null");
    for line in [
        "swapped [(5, 5), (6, 6), (3, 8), (3, 8), (5, 9), (2, 6)]",
        "shorter [(3, 3), (3, 3), (4, 4), (3, 5)]",
        "class [89, 2184]",
        "wider [(0, 3), (2, 5), (0, 5)]",
        "selector True []",
        "regions [(0, 2), (3, 2), (4, 5)]",
        "lines []",
        "live [7] 4 4",
        "outside 2 3 (-1, 0)",
        "heard [] ['move']",
    ] {
        assert!(l.said(line), "{line}: {:?}", l.t.app.console);
    }
}
