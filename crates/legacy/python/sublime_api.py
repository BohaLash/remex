"""The functions below the classes of the API that some plugins call. Most have
the name of a class and a method, and take the number of the object."""

import sublime

CLASSES = {c.__name__.lower(): c for c in (sublime.Window, sublime.View, sublime.Sheet, sublime.Settings)}
CLASSES["html_sheet"] = sublime.HtmlSheet


def plain(x):
    if isinstance(x, (sublime.Window, sublime.View, sublime.Sheet)):
        return x.id()
    return [plain(y) for y in x] if isinstance(x, list) else x


def method(cls, f):
    return lambda me, *args: plain(f(cls(me), *args))


# As they are now: plugins may replace those of the classes, and call these.
METHODS = {
    kind + "_" + name: method(cls, f)
    for kind, cls in CLASSES.items()
    for name, f in ((name, getattr(cls, name)) for name in dir(cls) if not name.startswith("__"))
    if callable(f)
}


def __getattr__(name):
    if name in METHODS:
        return METHODS[name]
    f = None if name.startswith("_") else getattr(sublime, name, None)
    if not callable(f):
        raise AttributeError(name)
    return lambda *args: plain(f(*args))


def plugin_host_ready():
    pass


def incompatible_syntax_patterns(path):
    return []


def run_syntax_test(path):
    raise NotImplementedError("tests of syntaxes cannot be run from plugins yet")


def view_selection_size(view):
    return len(sublime.View(view).sel())


def view_selection_get(view, index):
    return sublime.View(view).sel()[index]


def window_close_file(window, view, on_close=None):
    return sublime.View(view).close(on_close)
