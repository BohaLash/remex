"""The functions below the classes of the API that some plugins call. Most have
the name of a class and a method, and take the number of the object."""

import sublime

CLASSES = {c.__name__.lower(): c for c in (sublime.Window, sublime.View, sublime.Sheet, sublime.Settings)}
CLASSES["html_sheet"] = sublime.HtmlSheet


def plain(x):
    if isinstance(x, (sublime.Window, sublime.View, sublime.Sheet)):
        return x.id()
    return [plain(y) for y in x] if isinstance(x, list) else x


def __getattr__(name):
    for kind, cls in CLASSES.items():
        method = name[len(kind) + 1 :]
        if name.startswith(kind + "_") and callable(getattr(cls, method, None)):
            return lambda me, *args: plain(getattr(cls(me), method)(*args))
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
