"""Runs plugins that were written for Sublime Text.

The editor starts this program and talks to it with one JSON list per line:

    from the editor                         to the editor
    ["r", id, value]     result of a call   ["c", id, name, args]  a call
    ["e", id, text]      a call failed      ["d", id, value]       a request is done
    ["q", id, what, …]   a request          ["x", what, …]         a note
    ["n", what, …]       a note
"""

import heapq
import importlib
import importlib.machinery
import importlib.util
import json
import os
import sys
import threading
import time
import traceback
import types
from collections import deque


class Loop:
    """Does what others put into its queue, now or after a while."""

    def __init__(self):
        self.ready = deque()
        self.later = []
        self.count = 0
        self.changed = threading.Condition()

    def put(self, item):
        with self.changed:
            self.ready.append(item)
            self.changed.notify()

    def put_later(self, item, delay):
        with self.changed:
            self.count += 1
            heapq.heappush(self.later, (time.monotonic() + delay, self.count, item))
            self.changed.notify()

    def get(self, timers=True):
        with self.changed:
            while True:
                if self.ready:
                    return self.ready.popleft()
                wait = None
                if timers and self.later:
                    wait = self.later[0][0] - time.monotonic()
                    if wait <= 0:
                        return heapq.heappop(self.later)[2]
                self.changed.wait(wait)


main_loop, async_loop = Loop(), Loop()
main_thread = threading.get_ident()
write_lock = threading.Lock()
replies, waiting = {}, {}
last_id = 0
incoming = outgoing = None


def send(message):
    line = json.dumps(message, ensure_ascii=False, separators=(",", ":"), default=plain)
    data = line.encode("utf-8", "replace") + b"\n"
    with write_lock:
        outgoing.write(data)


def plain(x):
    """Gives JSON what it cannot write itself."""
    if hasattr(x, "to_json"):
        return x.to_json()
    if isinstance(x, (set, frozenset, tuple)) or hasattr(x, "__iter__"):
        return list(x)
    return str(x)


def call(name, *args):
    """Runs a function of the editor and waits for its result."""
    global last_id
    on_main = threading.get_ident() == main_thread
    with write_lock:
        last_id += 1
        me = last_id
    if not on_main:
        event = waiting[me] = threading.Event()
    send(["c", me, name, args])
    if on_main:
        # The editor may ask for something else before it answers.
        while me not in replies:
            serve(main_loop.get(timers=False))
    else:
        event.wait()
        del waiting[me]
    ok, value = replies.pop(me)
    if not ok:
        raise ValueError(value)
    return value


def read_messages():
    for line in incoming:
        try:
            m = json.loads(line)
        except ValueError:
            continue
        if m[0] in "re":
            me = m[1]
            event = waiting.get(me)
            if event:
                replies[me] = (m[0] == "r", m[2])
                event.set()
            else:
                main_loop.put(m)
        else:
            main_loop.put(m)
    # The editor is gone.
    os._exit(0)


def serve(m):
    if callable(m):
        return guarded(m)
    if m[0] in "re":
        replies[m[1]] = (m[0] == "r", m[2])
        return
    if m[0] == "q":
        value = guarded(requests[m[2]], *m[3:])
        send(["d", m[1], value])
    else:
        guarded(requests[m[1]], *m[2:])
    if not replies:
        sublime.end_of_request()


def guarded(f, *args, **kw):
    try:
        return f(*args, **kw)
    except Exception:
        log(traceback.format_exc())


def log(text):
    send(["x", "log", text.rstrip("\n")])


class Output:
    """What plugins print goes to the console of the editor."""

    encoding = "utf-8"
    errors = "replace"

    def __init__(self):
        self.parts = threading.local()

    def write(self, text):
        rest = getattr(self.parts, "text", "") + str(text)
        *lines, self.parts.text = rest.split("\n")
        for line in lines:
            log(line)
        return len(text)

    def flush(self):
        rest, self.parts.text = getattr(self.parts, "text", ""), ""
        if rest:
            log(rest)

    def isatty(self):
        return False

    def fileno(self):
        return 2


# Packages. Python finds their files itself, once a package knows its folder
# and its archive.

folders, archives = "", ""


class PackageFinder:
    def find_spec(self, name, path=None, target=None):
        if "." in name or not name:
            return None
        places = []
        folder = os.path.join(folders, name)
        if os.path.isdir(folder):
            places.append(folder)
        archive = os.path.join(archives, name + ".sublime-package")
        if os.path.isfile(archive):
            places.append(archive)
        if not places:
            return None
        found = None
        for p in places:
            finder = sys.path_importer_cache.get(p) or next(filter(None, map(lambda h: hook(h, p), sys.path_hooks)), None)
            found = finder and finder.find_spec("__init__")
            if found:
                break
        loader = PackageLoader(found)
        spec = importlib.machinery.ModuleSpec(name, loader, origin=places[0], is_package=True)
        spec.submodule_search_locations = places
        return spec


def hook(h, path):
    try:
        return h(path)
    except ImportError:
        return None


class PackageLoader:
    def __init__(self, init):
        self.init = init

    def create_module(self, spec):
        return None

    def exec_module(self, module):
        if self.init:
            code = self.init.loader.get_code(self.init.name)
            module.__file__ = self.init.origin
            exec(code, module.__dict__)


def load_plugins(names):
    for name in names:
        sublime_plugin.reload_plugin(name, tell=False)
    sublime_plugin.tell()


def run_async():
    while True:
        guarded(async_loop.get())


def main():
    global incoming, outgoing, folders, archives, sublime, sublime_plugin, requests
    # The protocol keeps the original streams for itself.
    incoming = os.fdopen(os.dup(0), "rb")
    outgoing = os.fdopen(os.dup(1), "wb", 0)
    nothing = os.open(os.devnull, os.O_RDONLY)
    os.dup2(nothing, 0)
    os.dup2(2, 1)
    sys.stdout = sys.stderr = Output()
    folders, archives, libraries = sys.argv[1:4]
    sys.modules["remex_host"] = sys.modules[__name__]
    for lib in ("python3", "python33", "python38"):
        sys.path.append(os.path.join(libraries, lib))
    sys.meta_path.append(PackageFinder())
    # Many old plugins use modules that newer versions of Python lack.
    if "imp" not in sys.modules and not importlib.util.find_spec("imp"):
        imp = types.ModuleType("imp")
        imp.reload = importlib.reload
        imp.new_module = types.ModuleType
        sys.modules["imp"] = imp

    import sublime
    import sublime_plugin

    requests = dict(sublime_plugin.requests)
    requests["load"] = load_plugins
    requests["callback"] = sublime.run_callback
    threading.Thread(target=read_messages, daemon=True).start()
    threading.Thread(target=run_async, daemon=True).start()
    send(["x", "ready"])
    while True:
        serve(main_loop.get())


if __name__ == "__main__":
    main()
