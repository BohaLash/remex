"""Runs plugins that were written for Sublime Text.

The editor starts this program and talks to it with one JSON list per line:

    from the editor                         to the editor
    ["r", id, value]     result of a call   ["c", id, name, args]  a call
    ["e", id, text]      a call failed      ["d", id, value]       a request is done
    ["q", id, what, …]   a request          ["x", what, …]         a note
    ["n", what, …]       a note
    ["s", id, what, …]   a note about what that call caused
"""

import heapq
import importlib
import importlib.abc
import importlib.machinery
import importlib.util
import json
import marshal
import os
import sys
import threading
import time
import traceback
import zipfile
from collections import deque

# Only for this process, see `lib.rs`.
os.environ.pop("MallocSpaceEfficient", None)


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

    def put_back(self, items):
        with self.changed:
            self.ready.extendleft(reversed(items))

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
    # Of the class, as stand-ins in tests seem to have everything.
    if hasattr(type(x), "to_json"):
        return x.to_json()
    if hasattr(type(x), "keys") and hasattr(type(x), "__getitem__"):
        return {k: x[k] for k in x.keys()}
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
        # The editor may ask for something else before it answers. What the call
        # caused is told before it returns, and all else that the editor does
        # not wait for has to come after what runs now.
        held, caused = [], []
        while me not in replies:
            m = main_loop.get(timers=False)
            if not callable(m) and m[0] == "s" and m[1] == me:
                caused.append(m)
            elif callable(m) or m[0] in "ns":
                held.append(m)
            else:
                if m[0] == "q":
                    tell(caused)
                serve(m)
        main_loop.put_back(held)
        tell(caused)
    else:
        event.wait()
        del waiting[me]
    ok, value = replies.pop(me)
    if not ok:
        wrong_type = " must be " in value or value.endswith(" is missing")
        raise (TypeError if wrong_type else ValueError)(value)
    return value


def tell(notes):
    while notes:
        serve(notes.pop(0))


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
    if m[0] == "s":
        guarded(requests[m[2]], *m[3:])
    elif m[0] == "q":
        value = guarded(requests[m[2]], *m[3:])
        send(["d", m[1], value])
    else:
        guarded(requests[m[1]], *m[2:])
    if not replies:
        sublime.end_of_request()


def guarded(f, *args, **kw):
    try:
        return f(*args, **kw)
    except BaseException:
        # A plugin that wants to exit does not end the others, and some derive
        # their errors from this class.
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
SUFFIX = ".sublime-package"


def is_there(folder, name):
    """With this very name, even if capitals do not matter for the system."""
    return os.path.exists(os.path.join(folder, name)) and name in os.listdir(folder)


# In the names of modules, for the dots in names of packages.
DOT = "\u2024"


class PackageFinder:
    """Packages come before libraries with the same name, as in Sublime Text,
    but not before those of Python."""

    def find_spec(self, name, path=None, target=None):
        if "." in name or not name or name in getattr(sys, "stdlib_module_names", ()):
            return None
        places = []
        package, name = name, name.replace(DOT, ".")
        folder = os.path.join(folders, name)
        if is_there(folders, name) and os.path.isdir(folder):
            places.append(folder)
        if name == "Default":
            places.append(os.path.join(os.path.dirname(os.path.abspath(__file__)), name))
        archive = os.path.join(archives, name + SUFFIX)
        if is_there(archives, name + SUFFIX):
            places.insert(1 if os.path.isdir(folder) else 0, archive)
        if not places:
            return None
        found = None
        for p in places:
            found = importlib.machinery.PathFinder.find_spec("__init__", [p])
            if found:
                break
        loader = PackageLoader(found)
        spec = importlib.machinery.ModuleSpec(package, loader, origin=places[0], is_package=True)
        spec.submodule_search_locations = places
        return spec


class PackageLoader:
    def __init__(self, init):
        self.init = init

    def create_module(self, spec):
        return None

    def exec_module(self, module):
        if self.init:
            code = self.init.loader.get_code(self.init.name)
            module.__file__ = self.init.origin
            remex_python2.run_code(code, module)


class ArchiveFinder:
    """Finds modules in an archive, below a folder of it. That of Python does
    not tell modules their package before 3.10."""

    known = {}

    def __init__(self, path):
        end = path.find(SUFFIX) + len(SUFFIX)
        if end < len(SUFFIX) or not os.path.isfile(path[:end]):
            raise ImportError("not an archive of a package")
        self.path, self.archive = path, path[:end]
        self.prefix = path[end:].replace(os.sep, "/").strip("/")
        self.prefix += "/" if self.prefix else ""

    def files(self):
        changed = os.stat(self.archive).st_mtime_ns
        known = self.known.get(self.archive)
        if not known or known[0] != changed:
            files = zipfile.ZipFile(self.archive)
            folders = set()
            for name in files.namelist():
                while "/" in name:
                    name = name.rpartition("/")[0]
                    folders.add(name)
            known = self.known[self.archive] = changed, files, set(files.namelist()), folders
        return known[1:]

    def find_spec(self, name, target=None):
        inside = self.prefix + name.rpartition(".")[2]
        return self.find(name, inside) or self.find(name, self.with_capitals(inside))

    def with_capitals(self, inside):
        """Plugins made on a system that ignores capitals may mix them up."""
        ends = "", ".py", "/__init__.py", ".pyc", "/__init__.pyc"
        for file in self.files()[1]:
            for end in ends:
                if file.lower() == (inside + end).lower():
                    return file[: len(inside)]
        return None

    def find(self, name, inside):
        if inside is None:
            return None
        _, files, folders = self.files()
        # Some packages have only the compiled form of their modules.
        ends = ("/__init__.py", True), ("/__init__.pyc", True), (".py", False), (".pyc", False)
        for end, is_package in ends:
            file = inside + end
            if file in files:
                loader = ArchiveLoader(self, file, is_package)
                origin = os.path.join(self.archive, file)
                spec = importlib.machinery.ModuleSpec(name, loader, origin=origin, is_package=is_package)
                spec.has_location = True
                if is_package:
                    spec.submodule_search_locations = [os.path.join(self.archive, inside)]
                return spec
        if inside in folders:
            spec = importlib.machinery.ModuleSpec(name, None, is_package=True)
            spec.submodule_search_locations = [os.path.join(self.archive, inside)]
            return spec
        return None


class ArchiveLoader(importlib.abc.InspectLoader):
    def __init__(self, finder, file, package):
        self.finder, self.file, self.package = finder, file, package

    def is_package(self, name):
        return self.package

    def get_filename(self, name=None):
        return os.path.join(self.finder.archive, self.file)

    def get_data(self, path):
        inside = os.path.relpath(path, self.finder.archive).replace(os.sep, "/")
        try:
            return self.finder.files()[0].read(inside)
        except KeyError:
            raise FileNotFoundError(path) from None

    def get_source(self, name):
        if self.file.endswith(".pyc"):
            return None
        return importlib.util.decode_source(self.get_data(self.get_filename()))

    def get_code(self, name):
        path = self.get_filename()
        if self.file.endswith(".pyc"):
            data = self.get_data(path)
            if data[:4] != importlib.util.MAGIC_NUMBER:
                raise ImportError("%s was compiled for another version of Python" % path, name=name)
            return marshal.loads(data[16:])
        return importlib.machinery.SourceFileLoader(name, path).source_to_code(self.get_data(path), path)

    def get_resource_reader(self, name):
        return ArchiveReader(self.finder.archive, self.file.rpartition("/")[0]) if self.package else None


class ArchiveReader:
    """For `importlib.resources`."""

    def __init__(self, archive, folder):
        self.archive, self.folder = archive, folder

    def files(self):
        return zipfile.Path(self.archive, self.folder and self.folder + "/")

    def open_resource(self, name):
        try:
            return self.files().joinpath(name).open("rb")
        except KeyError:
            raise FileNotFoundError(name) from None

    def resource_path(self, name):
        # There is no file, so that Python makes one for a while.
        raise FileNotFoundError(name)

    def is_resource(self, name):
        return self.files().joinpath(name).is_file()

    def contents(self):
        return (item.name for item in self.files().iterdir())


def load_plugins(names):
    for name in names:
        sublime_plugin.reload_plugin(name, tell=False)
    sublime_plugin.tell()
    # After what plugins do once they are loaded.
    main_loop.put(sublime_plugin.greet)


def run_async():
    while True:
        guarded(async_loop.get())


def main():
    global incoming, outgoing, folders, archives, sublime, sublime_plugin, remex_python2, requests
    # The protocol keeps the original streams for itself.
    incoming = os.fdopen(os.dup(0), "rb")
    outgoing = os.fdopen(os.dup(1), "wb", 0)
    nothing = os.open(os.devnull, os.O_RDONLY)
    os.dup2(nothing, 0)
    os.dup2(2, 1)
    sys.stdout = sys.stderr = Output()
    folders, archives, libraries = sys.argv[1:4]
    sys.modules["remex_host"] = sys.modules[__name__]
    # Those of Package Control come first where they fit this Python best.
    for lib in ("python3", "python314", "python3.13", "python38", "python33"):
        sys.path.append(os.path.join(libraries, lib))
    # Plugins count on some names of Package Control, which may not be there.
    if not PackageFinder().find_spec("Package Control"):
        sys.path.append(os.path.join(os.path.dirname(os.path.abspath(__file__)), "fallback"))
    # Libraries that plugins expect to be there, unless a package brought them.
    sys.path.append(os.path.join(os.path.dirname(os.path.abspath(__file__)), "libraries"))
    # A Python with setuptools has a hook for its own `distutils`, which is not
    # what old plugins expect.
    sys.meta_path[:] = [f for f in sys.meta_path if type(f).__name__ != "DistutilsMetaFinder"]
    sys.path_hooks.insert(0, ArchiveFinder)
    sys.meta_path.insert(0, PackageFinder())
    import remex_convert
    import remex_older
    import remex_python2

    remex_convert.start(sys.argv[4])
    remex_older.install()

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
