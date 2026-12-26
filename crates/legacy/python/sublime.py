"""The `sublime` module for plugins, on top of the API of the editor."""

import copy as _copy
import enum as _enum
import html  # noqa: F401  Some use these from here.
import html as _html
import io  # noqa: F401
import json  # noqa: F401
import json as _json
import os as _os
import sys  # noqa: F401
import re as _re
import threading as _threading

import remex_host as _host

_call = _host.call

TYPE_CHECKING = False


def _names(kind, prefix, name, **values):
    """Makes a class of numbers, and constants for them as in the older API."""
    c = kind(name, values, module=__name__)
    globals()[name] = c
    if prefix is not None:
        globals().update((prefix + k, v) for k, v in c.__members__.items() if k != "NONE")


_names(_enum.IntEnum, "HOVER_", "HoverZone", TEXT=1, GUTTER=2, MARGIN=3)
_names(
    _enum.IntFlag, "", "NewFileFlags", NONE=0, ENCODED_POSITION=1, TRANSIENT=4, FORCE_GROUP=8, SEMI_TRANSIENT=16,
    ADD_TO_SELECTION=32, REPLACE_MRU=64, CLEAR_TO_RIGHT=128, FORCE_CLONE=256,
)
_names(_enum.IntFlag, "", "FindFlags", NONE=0, LITERAL=1, IGNORECASE=2, WHOLEWORD=4, REVERSE=8, WRAP=16)
_names(_enum.IntFlag, "", "QuickPanelFlags", NONE=0, MONOSPACE_FONT=1, KEEP_OPEN_ON_FOCUS_LOST=2, WANT_EVENT=4)
_names(
    _enum.IntFlag, "", "PopupFlags", NONE=0, COOPERATE_WITH_AUTO_COMPLETE=2, HIDE_ON_MOUSE_MOVE=4,
    HIDE_ON_MOUSE_MOVE_AWAY=8, KEEP_ON_SELECTION_MODIFIED=16, HIDE_ON_CHARACTER_EVENT=32,
)
_names(
    _enum.IntFlag, "", "RegionFlags", NONE=0, DRAW_EMPTY=1, HIDE_ON_MINIMAP=2, DRAW_EMPTY_AS_OVERWRITE=4,
    PERSISTENT=16, DRAW_NO_FILL=32, HIDDEN=128, DRAW_NO_OUTLINE=256, DRAW_SOLID_UNDERLINE=512,
    DRAW_STIPPLED_UNDERLINE=1024, DRAW_SQUIGGLY_UNDERLINE=2048, NO_UNDO=8192,
)
_names(
    _enum.IntEnum, "OP_", "QueryOperator", EQUAL=0, NOT_EQUAL=1, REGEX_MATCH=2, NOT_REGEX_MATCH=3,
    REGEX_CONTAINS=4, NOT_REGEX_CONTAINS=5,
)
_names(
    _enum.IntFlag, "CLASS_", "PointClassification", NONE=0, WORD_START=1, WORD_END=2, PUNCTUATION_START=4,
    PUNCTUATION_END=8, SUB_WORD_START=16, SUB_WORD_END=32, LINE_START=64, LINE_END=128, EMPTY_LINE=256,
)
_names(
    _enum.IntFlag, "", "AutoCompleteFlags", NONE=0, INHIBIT_WORD_COMPLETIONS=8, INHIBIT_EXPLICIT_COMPLETIONS=16,
    DYNAMIC_COMPLETIONS=32, INHIBIT_REORDER=128,
)
_names(_enum.IntFlag, "COMPLETION_FLAG_", "CompletionItemFlags", NONE=0, KEEP_PREFIX=1)
_names(_enum.IntEnum, "COMPLETION_FORMAT_", "CompletionFormat", TEXT=0, SNIPPET=1, COMMAND=2)
_names(_enum.IntEnum, None, "UIElement", SIDE_BAR=1, MINIMAP=2, TABS=4, STATUS_BAR=8, MENU=16, OPEN_FILES=32)
_names(_enum.IntEnum, "DIALOG_", "DialogResult", CANCEL=0, YES=1, NO=2)
_names(_enum.IntEnum, "LAYOUT_", "PhantomLayout", INLINE=0, BELOW=1, BLOCK=2)
_names(_enum.IntEnum, "SYMBOL_SOURCE_", "SymbolSource", ANY=0, INDEX=1, OPEN_FILES=2)
_names(_enum.IntEnum, "SYMBOL_TYPE_", "SymbolType", ANY=0, DEFINITION=1, REFERENCE=2)
_names(
    _enum.IntEnum, "KIND_ID_", "KindId", AMBIGUOUS=0, KEYWORD=1, TYPE=2, FUNCTION=3, NAMESPACE=4, NAVIGATION=5,
    MARKUP=6, VARIABLE=7, SNIPPET=8, COLOR_REDISH=9, COLOR_ORANGISH=10, COLOR_YELLOWISH=11, COLOR_GREENISH=12,
    COLOR_CYANISH=13, COLOR_BLUISH=14, COLOR_PURPLISH=15, COLOR_PINKISH=16, COLOR_DARK=17, COLOR_LIGHT=18,
)

HTML = 1
DRAW_OUTLINED = RegionFlags.DRAW_NO_FILL  # noqa: F821
for _kind in list(KindId)[:8]:  # noqa: F821
    globals()["KIND_" + _kind.name] = (_kind, "", "")
KIND_SNIPPET = (KindId.SNIPPET, "s", "Snippet")  # noqa: F821


# Functions that the editor calls later

_callbacks, _groups = {}, {}
_next = 0


def _callback(f, group=None, once=False):
    global _next
    if f is None:
        return None
    _next += 1
    _callbacks[_next] = (f, once)
    if group is not None:
        group.append(_next)
    return _next


def run_callback(me, args):
    f, once = _callbacks.get(me, (None, False))
    if once:
        _callbacks.pop(me, None)
    if f:
        f(*args)


class _Group:
    """What an overlay or popup may call, until another one replaces it."""

    def __init__(self, name):
        self.name = name

    def __enter__(self):
        self.old, self.new = _groups.get(self.name, []), []
        _groups[self.name] = self.new
        return self.new

    def __exit__(self, *_):
        for me in self.old:
            _callbacks.pop(me, None)


# Functions of the module


def version():
    return "4215"


def platform():
    return _once("app.platform")


def arch():
    return _once("app.arch")


def channel():
    return "stable"


_constants = {}


def _once(name):
    if name not in _constants:
        _constants[name] = _call(name)
    return _constants[name]


def executable_path():
    return _once("app.executable_path")


def executable_hash():
    return ("", "", "")


def packages_path():
    return _once("app.packages_path")


def installed_packages_path():
    return _once("app.installed_packages_path")


def lib_path():
    return _os.path.join(_os.path.dirname(packages_path()), "Lib")


def cache_path():
    return _once("app.cache_path")


def status_message(msg):
    _call("app.status_message", str(msg))


def _ask(text, buttons):
    """Waits for an answer. The editor goes on meanwhile."""
    return _call("app.ask", str(text), buttons)


def error_message(msg):
    _ask(msg, ["OK"])


def message_dialog(msg):
    _ask(msg, ["OK"])


def ok_cancel_dialog(msg, ok_title="", title=""):
    return _ask(msg, [ok_title or "OK", "Cancel"]) == 0


def yes_no_cancel_dialog(msg, yes_title="", no_title="", title=""):
    return {0: DIALOG_YES, 1: DIALOG_NO}.get(_ask(msg, [yes_title or "Yes", no_title or "No", "Cancel"]), DIALOG_CANCEL)


def _paths(callback, many, **options):
    def done(paths):
        callback((paths if many else paths[0]) if paths else None)

    _call("app.file_dialog", options, _callback(done, once=True))


def open_dialog(callback, file_types=[], directory=None, multi_select=False, allow_folders=False):
    _paths(callback, multi_select, directory=directory, multiple=multi_select)


def save_dialog(callback, file_types=[], directory=None, name=None, extension=None):
    _paths(callback, False, save=True, directory=directory, name=name)


def select_folder_dialog(callback, directory=None, multi_select=False):
    _paths(callback, multi_select, folders=True, directory=directory, multiple=multi_select)


def choose_font_dialog(callback, default=None):
    default = default or {}
    _call("app.choose_font", default.get("font_face") or "", default.get("font_size"), _callback(callback))


def run_command(cmd, args=None):
    _call("app.run_command", cmd, args)


def format_command(cmd, args=None):
    if not args:
        return cmd
    return cmd + " " + _json.dumps(
        args, ensure_ascii=False, sort_keys=True, separators=(",", ":"), default=_host.plain
    )


def html_format_command(cmd, args=None):
    return _html.escape(format_command(cmd, args), quote=True)


def command_url(cmd, args=None):
    return "subl:" + html_format_command(cmd, args)


def get_clipboard(size_limit=16777216):
    return _call("app.get_clipboard")[:size_limit]


def get_clipboard_async(callback, size_limit=16777216):
    set_timeout(lambda: callback(get_clipboard(size_limit)))


def set_clipboard(text):
    _call("app.set_clipboard", str(text))


def _logging(name):
    state = [False]

    def switch(flag=None):
        state[0] = not state[0] if flag is None else flag

    switch.__name__ = name
    return switch, lambda: state[0]


log_commands, get_log_commands = _logging("log_commands")
log_input, get_log_input = _logging("log_input")
log_fps, get_log_fps = _logging("log_fps")
log_result_regex, get_log_result_regex = _logging("log_result_regex")
log_indexing, get_log_indexing = _logging("log_indexing")
log_build_systems, get_log_build_systems = _logging("log_build_systems")
log_control_tree, get_log_control_tree = _logging("log_control_tree")


def score_selector(scope_name, selector):
    return _call("app.score_selector", scope_name, selector)


def load_resource(name):
    try:
        return _call("app.load_resource", name)
    except ValueError:
        raise FileNotFoundError(name)


def load_binary_resource(name):
    try:
        return _call("app.load_binary_resource", name).encode("latin-1")
    except ValueError:
        raise FileNotFoundError(name)


def find_resources(pattern):
    return _call("app.find_resources", pattern)


def encode_value(value, pretty=False, update_text=None):
    if not pretty:
        return _json.dumps(value, ensure_ascii=False, sort_keys=True, default=_host.plain)
    return _pretty(_json.loads(_json.dumps(value, default=_host.plain)), "") + "\n"


def _copied(value):
    """A copy of plain values, with sorted keys as all settings have."""
    text = _json.dumps(value, default=_host.plain)
    return _json.loads(text, object_pairs_hook=lambda pairs: dict(sorted(pairs, key=lambda p: p[0])))


def _pretty(value, indent):
    """As in the files that Sublime Text writes: brackets have their own lines."""
    if not isinstance(value, (dict, list)):
        return _json.dumps(value, ensure_ascii=False)
    more = indent + "\t"
    if isinstance(value, list):
        parts = [_pretty(x, more) for x in value]
        brackets = "[]"
    else:
        name = lambda k, x: _json.dumps(k, ensure_ascii=False) + ":" + (
            "\n" + more if isinstance(x, (dict, list)) else " "
        )
        parts = [name(k, value[k]) + _pretty(value[k], more) for k in sorted(value)]
        brackets = "{}"
    inside = "".join(more + p + ("," if i + 1 < len(parts) else "") + "\n" for i, p in enumerate(parts))
    return brackets[0] + "\n" + inside + indent + brackets[1]


def decode_value(data):
    return _call("app.decode_value", data)


def expand_variables(value, variables):
    return _call("app.expand_variables", value, variables)


def set_timeout(callback, delay=0):
    if callable(callback):
        _host.main_loop.put_later(callback, delay / 1000)


def set_timeout_async(callback, delay=0):
    if callable(callback):
        _host.async_loop.put_later(callback, delay / 1000)


def active_window():
    w = _call("app.active_window")
    return Window(w if w is not None else -1)


def windows():
    return [Window(w) for w in _call("app.windows")]


def get_macro():
    return _call("app.macro")


def project_history():
    return _call("app.recent_projects")


def folder_history():
    return _call("app.recent_folders")


def ui_info():
    i = _call("app.ui_info")
    style = "dark" if i["dark"] else "light"
    palette = dict(i["colors"], background=i["background"], foreground=i["foreground"])
    palette.setdefault("accent", palette.get("bluish", i["foreground"]))
    return {
        "system": {"style": style},
        "theme": {"resolved_value": i["theme"], "value": i["theme"], "style": style, "palette": palette},
        "color_scheme": {
            "resolved_value": i["color_scheme"], "value": i["color_scheme"], "style": style, "palette": palette,
        },
    }


class FileTooLargeError(FileNotFoundError):
    """A resource is larger than what is allowed."""


class Syntax:
    def __init__(self, path, name, hidden, scope):
        self.path, self.name, self.hidden, self.scope = path, name, hidden, scope

    def __eq__(self, other):
        return isinstance(other, Syntax) and self.path == other.path

    def __hash__(self):
        return hash(self.path)

    def __repr__(self):
        return "Syntax(%r, %r, %r, %r)" % (self.path, self.name, self.hidden, self.scope)


def _syntax(s):
    return s and Syntax(s["path"], s["name"], s["hidden"], s["scope"])


def list_syntaxes():
    return [_syntax(s) for s in _call("app.list_syntaxes")]


def syntax_from_path(path):
    return next((s for s in list_syntaxes() if s.path == path), None)


def find_syntax_by_name(name):
    return [s for s in list_syntaxes() if s.name == name]


def find_syntax_by_scope(scope):
    return [s for s in list_syntaxes() if s.scope == scope]


def find_syntax_for_file(path, first_line=""):
    return _syntax(_call("app.find_syntax_for_file", path, first_line))


# Settings


class Settings:
    """Settings of a view, or of a file."""

    def __init__(self, me=None, name=None):
        self.settings_id, self._name = me, name
        self._values = None

    def _all(self):
        if self._values is None:
            self._values = _call("settings.load", self._name) or {}
        return self._values

    def get(self, key, default=None):
        if self._name is None:
            value = _call("view.get_setting", self.settings_id, key, default)
            # Plugins look for the file of this name.
            if value == "auto" and key in ("color_scheme", "theme"):
                value = _call("view.auto_setting", self.settings_id, key)
            # A closed view has none.
            if value is None and default is not None and not _call("view.is_valid", self.settings_id):
                return default
            return value
        value = self._all().get(key)
        if value == "auto" and key in ("color_scheme", "theme"):
            value = _call("app.auto_setting", key)
        # Changes of what plugins get do not change the settings.
        return default if value is None else _copy.deepcopy(value)

    def has(self, key):
        return _call("view.has_setting", self.settings_id, key) if self._name is None else key in self._all()

    def set(self, key, value):
        if self._name is None:
            if _call("view.set_setting", self.settings_id, key, value):
                _notify(self.settings_id)
            return
        values = self._all()
        # Lists and the like must not change when the plugin changes its own.
        value = _copied(value)
        if key not in values or values[key] != value:
            values[key] = value
            _changes.setdefault(self._name, {})[key] = value
            _call("settings.set", self._name, key, value)
            _notify("file:" + self._name)

    def erase(self, key):
        if self._name is None:
            if _call("view.erase_setting", self.settings_id, key):
                _notify(self.settings_id)
            return
        values = self._all()
        if key in values:
            old, default = values.pop(key), _call("settings.default", self._name, key)
            if default is not None:
                values[key] = default
            _changes.setdefault(self._name, {})[key] = None
            _call("settings.set", self._name, key, None)
            if default != old:
                _notify("file:" + self._name)

    def to_dict(self):
        return _call("view.settings", self.settings_id) if self._name is None else _copy.deepcopy(self._all())

    def setdefault(self, key, value=None):
        if key not in self:
            self.set(key, value)
        return self.get(key)

    def update(self, other=(), **kwargs):
        for k, v in dict(other, **kwargs).items():
            self.set(k, v)

    def __eq__(self, other):
        return isinstance(other, Settings) and self._key() == other._key()

    def __hash__(self):
        return hash(self._key())

    def _key(self):
        return self.settings_id if self._name is None else "file:" + self._name

    def add_on_change(self, tag, callback):
        _watchers.setdefault(self._key(), {}).setdefault(tag, []).append(callback)

    def clear_on_change(self, tag):
        _watchers.get(self._key(), {}).pop(tag, None)

    __contains__ = has
    __setitem__ = set
    __delitem__ = erase

    def __getitem__(self, key):
        return self.get(key)


class _WindowSettings(Settings):
    """What plugins keep for a window. Neither views nor files know of it."""

    def __init__(self, window):
        super().__init__(name="window:%s" % window)
        self._values = self._own = {}

    def set(self, key, value):
        value = _copied(value)
        if key not in self._own or self._own[key] != value:
            self._own[key] = value
            _notify(self._key())

    def erase(self, key):
        if self._own.pop(key, None) is not None:
            _notify(self._key())


_files, _changes, _watchers, _window_settings = {}, {}, {}, {}


def _settings_name(base_name):
    name = base_name.rsplit("/", 1)[-1]
    # The preferences had these names long ago.
    old = "Base File.sublime-settings", "Global.sublime-settings"
    return "Preferences.sublime-settings" if name in old else name


def load_settings(base_name):
    name = _settings_name(base_name)
    if name not in _files:
        _files[name] = Settings(name=name)
    return _files[name]


def save_settings(base_name):
    name = _settings_name(base_name)
    changes = _changes.pop(name, None)
    if changes:
        _call("settings.save", name, changes)


def _notify(key):
    for callbacks in list(_watchers.get(key, {}).values()):
        for f in list(callbacks):
            _host.guarded(f)


def settings_changed(view):
    if view is not None:
        return _notify(view)
    for name, s in list(_files.items()):
        if s._values is None:
            continue
        new = _call("settings.load", name) or {}
        # What was set without saving stays.
        for k, v in _changes.get(name, {}).items():
            new.pop(k, None) if v is None else new.__setitem__(k, v)
        if new != s._values:
            s._values = new
            _notify("file:" + name)
    for key in [k for k in _watchers if not isinstance(k, str)]:
        _notify(key)


# Text


class Region:
    __slots__ = ["a", "b", "xpos"]

    def __init__(self, a, b=None, xpos=-1):
        self.a, self.b, self.xpos = a, a if b is None else b, xpos

    def to_json(self):
        return [self.a, self.b]

    def __iter__(self):
        return iter((self.a, self.b))

    def __str__(self):
        return "(%s, %s)" % (self.a, self.b)

    def __repr__(self):
        return "Region(%s, %s)" % (self.a, self.b)

    def __len__(self):
        return self.size()

    def __eq__(self, other):
        return isinstance(other, Region) and self.a == other.a and self.b == other.b

    def __hash__(self):
        return hash((self.a, self.b))

    def __lt__(self, other):
        return (self.begin(), self.end()) < (other.begin(), other.end())

    def __contains__(self, x):
        return self.contains(x)

    def empty(self):
        return self.a == self.b

    def begin(self):
        return min(self.a, self.b)

    def end(self):
        return max(self.a, self.b)

    def size(self):
        return abs(self.a - self.b)

    def contains(self, x):
        if isinstance(x, Region):
            return self.begin() <= x.begin() and x.end() <= self.end()
        return self.begin() <= x <= self.end()

    def cover(self, other):
        a, b = min(self.begin(), other.begin()), max(self.end(), other.end())
        return Region(a, b) if self.a <= self.b else Region(b, a)

    def intersection(self, other):
        a, b = max(self.begin(), other.begin()), min(self.end(), other.end())
        return Region(a, b) if a < b else Region(0)

    def intersects(self, other):
        if self == other:
            return True
        a, b, c, d = self.begin(), self.end(), other.begin(), other.end()
        return (a < d and c < b) or (self.empty() and c < a < d) or (other.empty() and a < c < b)

    def to_tuple(self):
        return (self.a, self.b)


def _region(r):
    return Region(-1, -1) if r is None else Region(r[0], r[1])


def _regions(rs):
    return [Region(r[0], r[1]) for r in rs or ()]


class HistoricPosition:
    __slots__ = ["pt", "row", "col", "col_utf16", "col_utf8"]

    def __init__(self, pt, row, col, col_utf16, col_utf8):
        self.pt, self.row, self.col, self.col_utf16, self.col_utf8 = pt, row, col, col_utf16, col_utf8


class TextChange:
    __slots__ = ["a", "b", "len_utf16", "len_utf8", "str"]

    def __init__(self, pa, pb, len_utf8, len_utf16, s):
        self.a, self.b, self.len_utf8, self.len_utf16, self.str = pa, pb, len_utf8, len_utf16, s


class Edit:
    def __init__(self, view):
        self.view = view
        self.edit_token = 1


# Views whose selection was cleared by the plugin that runs. The editor always
# has a cursor, so it only hears about the regions that follow.
_cleared = set()


def end_of_request():
    _cleared.clear()


class Selection:
    def __init__(self, me):
        self.view_id = me

    def _get(self):
        return [] if self.view_id in _cleared else _regions(_call("view.sel", self.view_id))

    def _set(self, regions):
        if regions:
            _cleared.discard(self.view_id)
            _call("view.set_sel", self.view_id, regions)
        else:
            _cleared.add(self.view_id)

    def __len__(self):
        return len(self._get())

    def __iter__(self):
        # Changes made meanwhile show at once, but the number stays.
        regions, seen = self._get(), _host.last_id
        for i, r in enumerate(regions):
            if self.view_id in _cleared:
                r = Region(-1, -1)
            elif _host.last_id != seen:
                r = _region(_call("view.sel_at", self.view_id, i))
            yield r

    def __getitem__(self, i):
        return self._get()[i]

    def __delitem__(self, i):
        regions = self._get()
        del regions[i]
        self._set(regions)

    def __eq__(self, other):
        return list(self) == list(other)

    def __bool__(self):
        return len(self) > 0

    def is_valid(self):
        return _call("view.is_valid", self.view_id)

    def clear(self):
        _cleared.add(self.view_id)

    def add(self, x):
        self._set(self._get() + [Region(x) if isinstance(x, int) else x])

    def add_all(self, regions):
        self._set(self._get() + [Region(x) if isinstance(x, int) else x for x in regions])

    def subtract(self, region):
        out = []
        for r in self._get():
            if not r.intersects(region) and not region.contains(r):
                out.append(r)
                continue
            for a, b in ((r.begin(), region.begin()), (region.end(), r.end())):
                if a < b:
                    out.append(Region(a, b) if r.a <= r.b else Region(b, a))
        self._set(out)

    def contains(self, region):
        region = Region(region) if isinstance(region, int) else region
        return any(r.contains(region) for r in self._get())

    def has_empty_region(self):
        return any(r.empty() for r in self._get())

    def has_non_empty_region(self):
        return any(not r.empty() for r in self._get())

    def has_multiple_non_empty_regions(self):
        return sum(not r.empty() for r in self._get()) > 1


class Html:
    def __init__(self, data):
        self.data = data


class Phantom:
    def __init__(self, region, content, layout=LAYOUT_INLINE, on_navigate=None):
        self.region, self.content, self.layout, self.on_navigate = region, content, layout, on_navigate
        self.id = None

    def to_tuple(self):
        return (self.region.to_tuple(), self.content, self.layout, self.on_navigate)

    def __eq__(self, other):
        return isinstance(other, Phantom) and self.to_tuple() == other.to_tuple()

    __hash__ = None


class PhantomSet:
    _count = 0

    def __init__(self, view, key=""):
        PhantomSet._count += 1
        self.view, self.key = view, "%s.set%d" % (key, PhantomSet._count)
        self.phantoms = []

    def __del__(self):
        # The view may be gone, and other threads may be waiting.
        if self.phantoms:
            view, key = self.view, self.key
            set_timeout(lambda: view.is_valid() and view.erase_phantoms(key))

    def update(self, new_phantoms):
        new_phantoms = list(new_phantoms)
        if self.phantoms:
            # Edits have moved those that are kept.
            _where_now(self.view, self.phantoms)
        kept = {id(p) for p in self.phantoms}
        for p in new_phantoms:
            if id(p) not in kept or p.id is None:
                p.id = _phantom_id()
        self.phantoms = new_phantoms
        _show_phantoms(self.view, self.key, new_phantoms)


# The phantoms of each view and key, and what links in them do.
_phantoms = {}
_phantom_links = {}
_last_phantom = 0
_phantom_callback = None


def _phantom_id():
    global _last_phantom
    _last_phantom += 1
    return _last_phantom


def _where_now(view, phantoms):
    for p, region in zip(phantoms, view.query_phantoms([p.id for p in phantoms])):
        if region.a >= 0:
            p.region = region


def _show_phantoms(view, key, phantoms):
    global _phantom_callback
    if _phantom_callback is None:
        _phantom_callback = _callback(_follow_phantom_link)
    for p in _phantoms.pop((view.id(), key), ()):
        _phantom_links.pop(p.id, None)
    if phantoms:
        _phantoms[view.id(), key] = list(phantoms)
    for p in phantoms:
        _phantom_links[p.id] = (view, p.on_navigate)
    shown = [[p.id, p.region, str(p.content), p.layout] for p in phantoms]
    _call("view.set_phantoms", view.id(), key, shown, _phantom_callback)


def _follow_phantom_link(me, href):
    view, on_navigate = _phantom_links.get(me, (None, None))
    if view:
        _open_link(on_navigate, view)(href)


# Completions


class CompletionItem:
    __slots__ = [
        "trigger", "annotation", "completion", "completion_format", "kind", "details", "flags",
    ]

    def __init__(
        self, trigger, annotation="", completion="", completion_format=COMPLETION_FORMAT_TEXT,
        kind=KIND_AMBIGUOUS, details="", flags=0,
    ):
        self.trigger, self.annotation, self.completion = trigger, annotation, completion
        self.completion_format, self.kind, self.details, self.flags = completion_format, kind, details, flags

    @classmethod
    def snippet_completion(cls, trigger, snippet, annotation="", kind=KIND_SNIPPET, details=""):
        return cls(trigger, annotation, snippet, COMPLETION_FORMAT_SNIPPET, kind, details)

    @classmethod
    def command_completion(cls, trigger, command, args={}, annotation="", kind=KIND_AMBIGUOUS, details=""):
        return cls(trigger, annotation, command + " " + encode_value(args), COMPLETION_FORMAT_COMMAND, kind, details)

    def __eq__(self, other):
        return isinstance(other, CompletionItem) and all(getattr(self, s) == getattr(other, s) for s in self.__slots__)

    def to_json(self):
        return {
            "trigger": self.trigger,
            "contents": self.completion or self.trigger,
            "annotation": self.annotation,
            "completion_format": ("text", "snippet", "command")[self.completion_format],
            "keep_prefix": bool(self.flags & COMPLETION_FLAG_KEEP_PREFIX),
            "kind": self.kind[0],
            "details": self.details,
        }


class CompletionList:
    def __init__(self, completions=None, flags=0):
        self.completions, self.flags, self.request = completions, flags, None

    def attach_to(self, request):
        self.request = request
        if self.completions is not None:
            send_completions(request, self.completions, self.flags)

    def set_completions(self, completions, flags=0):
        self.completions, self.flags = completions, flags
        if self.request is not None:
            send_completions(self.request, completions, flags)


def send_completions(request, items, flags):
    _host.send(["x", "completions", request, list(items or ()), int(flags)])


class ListInputItem:
    __slots__ = ["text", "value", "details", "annotation", "kind"]

    def __init__(self, text, value, details="", annotation="", kind=KIND_AMBIGUOUS):
        self.text, self.value, self.details, self.annotation, self.kind = text, value, details, annotation, kind


class QuickPanelItem:
    __slots__ = ["trigger", "details", "annotation", "kind"]

    def __init__(self, trigger, details="", annotation="", kind=KIND_AMBIGUOUS):
        self.trigger, self.details, self.annotation, self.kind = trigger, details, annotation, kind

    def to_json(self):
        kind = self.kind[0] if isinstance(self.kind, (tuple, list)) else self.kind
        return {"trigger": self.trigger, "details": self.details, "annotation": self.annotation, "kind": kind}


class SymbolRegion:
    __slots__ = ["name", "region", "syntax", "type", "kind"]

    def __init__(self, name, region, syntax, type, kind):
        self.name, self.region, self.syntax, self.type, self.kind = name, region, syntax, type, kind

    def __repr__(self):
        parts = (self.name, self.region, self.syntax, self.type, self.kind)
        return "SymbolRegion(%r, %r, syntax=%r, type=%r, kind=%r)" % parts


class SymbolLocation:
    __slots__ = ["path", "display_name", "row", "col", "syntax", "type", "kind"]

    def __init__(self, path, display_name, row, col, syntax="", type=SYMBOL_TYPE_DEFINITION, kind=KIND_AMBIGUOUS):
        self.path, self.display_name, self.row, self.col = path, display_name, row, col
        self.syntax, self.type, self.kind = syntax, type, kind

    def path_encoded_position(self):
        return "%s:%d:%d" % (self.path, self.row, self.col)


class ContextStackFrame:
    __slots__ = ["context_name", "source_file", "source_location"]

    def __init__(self, context_name, source_file, source_location):
        self.context_name, self.source_file = context_name, source_file
        self.source_location = source_location

    def __repr__(self):
        return "ContextStackFrame(%r, %r, %r)" % (self.context_name, self.source_file, self.source_location)


# Windows and views


class _Thing:
    def __eq__(self, other):
        return type(self) is type(other) and self.id() == other.id()

    def __hash__(self):
        return hash(self.id())

    def __bool__(self):
        return self.id() != 0

    def __repr__(self):
        return "%s(%r)" % (type(self).__name__, self.id())


class Sheet(_Thing):
    def __init__(self, me):
        self.sheet_id = me

    def _do(self, name, *args):
        return _call("view." + name, self.sheet_id, *args)

    def id(self):
        return self.sheet_id

    def view(self):
        return View(self.sheet_id)

    def window(self):
        me = self._do("window")
        return None if me is None else Window(me)

    def file_name(self):
        return self._do("file_name")

    def name(self):
        return self._do("name") or _os.path.basename(self.file_name() or "") or "untitled"

    def set_name(self, name):
        self._do("set_name", name)

    def is_valid(self):
        return self._do("is_valid")

    def is_semi_transient(self):
        return False

    def is_transient(self):
        w, group = self.window(), self.group()
        return group is not None and w.transient_sheet_in_group(group) == self

    def is_selected(self):
        w = self.window()
        return bool(w) and w.active_sheet() == self

    def group(self):
        w = self.window()
        group = w.get_sheet_index(self)[0] if w else -1
        return None if group < 0 else group

    def close(self, on_close=lambda closed: None):
        View(self.sheet_id).close(on_close)


class TextSheet(Sheet):
    pass


class ImageSheet(Sheet):
    def view(self):
        return None


class HtmlSheet(Sheet):
    def view(self):
        return None

    def set_contents(self, contents):
        self._do("set_page", str(contents))


def make_sheet(sheet_id):
    return (HtmlSheet if _call("view.is_page", sheet_id) else TextSheet)(sheet_id)


def _sheet(found):
    """From its number and whether it is a document."""
    return found and (HtmlSheet if found[1] else TextSheet)(found[0])


def _sheets(found):
    return [_sheet(f) for f in found or ()]


def _view(me):
    return None if me is None else View(me)


def _views(ids):
    return [View(v) for v in ids or ()]


class Window(_Thing):
    def __init__(self, me):
        self.window_id = me

    def _do(self, name, *args):
        return _call("window." + name, self.window_id, *args)

    def id(self):
        return self.window_id

    def is_valid(self):
        return self._do("is_valid")

    def hwnd(self):
        return 0

    def active_sheet(self):
        sheet = _sheet(self._do("active_sheet"))
        blank = None if sheet else _view(self._do("blank_view"))
        return blank.sheet() if blank else sheet

    def active_view(self):
        # Without tabs a new window has a view that becomes the first of them.
        return _view(self._do("active_view") or (None if self._do("active_sheet") else self._do("blank_view")))

    def new_html_sheet(self, name, contents, flags=0, group=-1):
        return _sheet(self._do("new_html_sheet", str(name), str(contents), bool(flags & TRANSIENT), group))

    def run_command(self, cmd, args=None):
        self._do("run_command", cmd, args)

    def new_file(self, flags=0, syntax=""):
        return _view(self._do("new_file", syntax))

    def open_file(self, fname, flags=0, group=-1):
        given = (flags & ENCODED_POSITION) | (4 if flags & (TRANSIENT | SEMI_TRANSIENT) else 0)
        given |= (16 if flags & ADD_TO_SELECTION else 0) | (64 if flags & FORCE_CLONE else 0)
        if group >= 0 and group != self.active_group():
            self.focus_group(group)
        me = self._do("open_file", str(fname), given)
        return View(-1 if me is None else me)

    def find_open_file(self, fname, group=-1):
        return _view(self._do("find_open_file", str(fname)))

    def file_history(self):
        return _call("app.recent_files")

    def num_groups(self):
        return self._do("num_groups")

    def active_group(self):
        return self._do("active_group")

    def focus_group(self, idx):
        self._do("focus_group", idx)

    def focus_sheet(self, sheet):
        self.focus_view(sheet)

    def focus_view(self, view):
        if view is not None:
            self._do("focus_view", view.id())

    def select_sheets(self, sheets):
        for sheet in sheets:
            return self.focus_view(sheet)

    def bring_to_front(self):
        self._do("bring_to_front")

    def get_sheet_index(self, sheet):
        return self.get_view_index(sheet)

    def get_view_index(self, view):
        return tuple(self._do("get_view_index", view.id()))

    def set_sheet_index(self, sheet, group, index):
        self.set_view_index(sheet, group, index)

    def set_view_index(self, view, group, index):
        self._do("set_view_index", view.id(), group, index)

    def sheets(self, *, include_transient=False):
        return _sheets(self._do("sheets", include_transient))

    def views(self, *, include_transient=False):
        return _views(self._do("views", include_transient))

    def selected_sheets(self):
        s = self.active_sheet()
        return [s] if s else []

    def selected_sheets_in_group(self, group):
        s = self.active_sheet_in_group(group)
        return [s] if s else []

    def active_sheet_in_group(self, group):
        return _sheet(self._do("active_sheet_in_group", group))

    def active_view_in_group(self, group):
        if group < 0:
            return None
        view = _view(self._do("active_view_in_group", group))
        return view or (self.active_view() if group == 0 and self.num_groups() == 1 else None)

    def sheets_in_group(self, group):
        return _sheets(self._do("sheets_in_group", group))

    def num_sheets_in_group(self, group):
        return len(self.sheets_in_group(group))

    def num_views_in_group(self, group):
        return len(self.views_in_group(group))

    def move_sheets_to_group(self, sheets, group, insertion_idx=-1, select=True):
        for sheet in sheets:
            if not isinstance(sheet, Sheet):
                raise TypeError("list must contain items of type sublime.Sheet only")
        active = self.active_sheet()
        for n, sheet in enumerate(sheets):
            self.set_sheet_index(sheet, group, insertion_idx + n if insertion_idx >= 0 else 1 << 30)
        self.focus_sheet(sheets[0] if select and sheets else active)

    def views_in_group(self, group):
        return _views(self._do("views_in_group", group))

    def transient_sheet_in_group(self, group):
        return _sheet(self._do("transient_sheet_in_group", group))

    def transient_view_in_group(self, group):
        return _view(self._do("transient_view_in_group", group))

    def promote_sheet(self, sheet):
        pass

    def layout(self):
        return self._do("layout")

    get_layout = layout

    def set_layout(self, layout):
        self._do("set_layout", layout)

    def create_output_panel(self, name, unlisted=False):
        return _view(self._do("create_output_panel", name))

    def get_output_panel(self, name):
        return self.create_output_panel(name)

    def find_output_panel(self, name):
        return _view(self._do("find_output_panel", name))

    def create_io_panel(self, name, on_input, unlisted=False):
        output, field = self._do("create_io_panel", name, _callback(on_input))
        return View(output), View(field)

    def find_io_panel(self, name):
        output, field = self._do("find_io_panel", name)
        return _view(output), _view(field)

    def destroy_output_panel(self, name):
        self._do("destroy_output_panel", name)

    def active_panel(self):
        return self._do("active_panel")

    def panels(self):
        return self._do("panels")

    def get_view_by_id(self, me):
        return next((v for v in self.views(include_transient=True) if v.id() == me), None)

    def show_quick_panel(self, items, on_select, flags=0, selected_index=-1, on_highlight=None, placeholder=None):
        selected = on_select
        if flags & WANT_EVENT:
            selected = lambda i: on_select(i, {"modifier_keys": {}})
        with _Group("overlay") as group:
            shown = [list(i) if isinstance(i, tuple) else i for i in items]
            select, highlight = _callback(selected, group), _callback(on_highlight, group)
            self._do("show_quick_panel", shown, max(selected_index, 0), placeholder, select, highlight)

    def show_input_panel(self, caption, initial_text, on_done=None, on_change=None, on_cancel=None):
        view = self._input(caption, initial_text, on_done, on_change, on_cancel)
        # The first text counts as a change.
        if on_change:
            _host.guarded(on_change, str(initial_text))
        return view

    def _input(self, caption, initial_text, *callbacks):
        with _Group("overlay") as group:
            f = [_callback(f, group) for f in callbacks]
            return _view(self._do("show_input_panel", str(caption), str(initial_text), *f))

    def folders(self):
        return self._do("folders")

    def project_file_name(self):
        return self._do("project_file_name")

    def workspace_file_name(self):
        return None

    def project_data(self):
        return self._do("project_data")

    def set_project_data(self, data):
        self._do("set_project_data", data)

    def settings(self):
        return _window_settings.setdefault(self.window_id, _WindowSettings(self.window_id))

    def template_settings(self):
        key = "%d:template" % self.window_id
        return _window_settings.setdefault(key, _WindowSettings(key))

    def symbol_locations(self, sym, source=0, type=0, kind_id=0, kind_letter=""):
        out = []
        for kind, definitions in ((SYMBOL_TYPE_DEFINITION, True), (SYMBOL_TYPE_REFERENCE, False)):
            if type in (SYMBOL_TYPE_ANY, kind):
                for p in self._do("lookup_symbol", sym, definitions):
                    name = _os.path.basename(p["path"])
                    out.append(SymbolLocation(p["path"], name, p["row"], p["col"], "", kind))
        return out

    def lookup_symbol_in_index(self, symbol):
        found = self.symbol_locations(symbol, 0, SYMBOL_TYPE_DEFINITION)
        return [(s.path, s.display_name, (s.row, s.col)) for s in found]

    lookup_symbol_in_open_files = lookup_symbol_in_index

    def lookup_references_in_index(self, symbol):
        found = self.symbol_locations(symbol, 0, SYMBOL_TYPE_REFERENCE)
        return [(s.path, s.display_name, (s.row, s.col)) for s in found]

    lookup_references_in_open_files = lookup_references_in_index

    def extract_variables(self):
        return self._do("extract_variables")

    def status_message(self, msg):
        self._do("status_message", str(msg))

    def close(self):
        self._do("close")

    def is_sidebar_visible(self):
        return self._do("is_sidebar_visible")

    def set_sidebar_visible(self, flag, animate=True):
        self._do("set_visible", "sidebar", bool(flag))

    def is_minimap_visible(self):
        return self._do("is_minimap_visible")

    def set_minimap_visible(self, flag):
        self._do("set_visible", "minimap", bool(flag))

    def is_status_bar_visible(self):
        return self._do("is_status_bar_visible")

    def set_status_bar_visible(self, flag):
        self._do("set_visible", "status_bar", bool(flag))

    def get_tabs_visible(self):
        return self._do("get_tabs_visible")

    def set_tabs_visible(self, flag):
        self._do("set_visible", "tabs", bool(flag))

    def is_menu_visible(self):
        return True

    def set_menu_visible(self, flag):
        pass


class Buffer(_Thing):
    def __init__(self, me, view=None):
        self.buffer_id, self._view = me, view

    def id(self):
        return self.buffer_id

    def is_valid(self):
        return bool(self.views())

    def views(self):
        every = (v for w in windows() for v in w.views(include_transient=True))
        return [v for v in every if v.buffer_id() == self.buffer_id]

    def primary_view(self):
        views = self.views()
        return min(views, key=lambda v: v.id()) if views else self._view

    def file_name(self):
        v = self.primary_view()
        return v and v.file_name()


# What a view that is closed answers
_GONE = {
    "buffer_id": 0, "change_count": 0, "encoding": "", "line_endings": "", "score_selector": 0,
    "indentation_level": 0, "line_height": 0.0, "em_width": 0.0, "command_history": ("", None, 0),
}
_GONE.update(dict.fromkeys(("text_point", "text_point_utf8", "text_point_utf16"), 0))
_GONE.update(dict.fromkeys(("rowcol", "rowcol_utf8", "rowcol_utf16"), (0, 0)))
_GONE.update(dict.fromkeys(("visible_region", "line", "full_line", "word", "extract_scope"), (0, 0)))
_GONE.update(dict.fromkeys((
    "viewport_position", "viewport_extent", "layout_extent", "text_to_layout", "window_to_layout", "layout_to_window",
    "text_to_window"), (0.0, 0.0)))


class View(_Thing):
    def __init__(self, me):
        self.view_id = me
        self.selection = Selection(me)

    def _do(self, name, *args):
        answer = _call("view." + name, self.view_id, *args)
        return _GONE.get(name) if answer is None else answer

    def _region(self, name, *args):
        return _region(self._do(name, *args))

    def __len__(self):
        return self.size()

    def id(self):
        return self.view_id

    def buffer_id(self):
        return self._do("buffer_id")

    def buffer(self):
        return Buffer(self.buffer_id(), self)

    def sheet_id(self):
        return self.view_id

    def sheet(self):
        return TextSheet(self.view_id)

    def element(self):
        name = self._do("element") or ""
        if name.startswith("output."):
            return "output:output"
        return None if name.startswith("input.") else name or None

    def is_valid(self):
        return _call("view.is_valid", self.view_id)

    def is_primary(self):
        return all(c > self.view_id for c in self._do("clones") or ())

    def clones(self):
        return _views(self._do("clones"))

    def window(self):
        w = self._do("window")
        return None if w is None else Window(w)

    def file_name(self):
        return self._do("file_name")

    def name(self):
        return self._do("name") or ""

    def set_name(self, name):
        self._do("set_name", name)

    def retarget(self, new_fname):
        self._do("retarget", new_fname)

    def close(self, on_close=lambda closed: None):
        closed = bool(self._do("close"))
        if on_close:
            on_close(closed)
        return closed

    def reset_reference_document(self):
        self._do("reset_reference_document")

    def set_reference_document(self, reference):
        self._do("set_reference_document", reference)

    def is_loading(self):
        return False

    def is_dirty(self):
        return bool(self._do("is_dirty"))

    def is_read_only(self):
        return bool(self._do("is_read_only"))

    def set_read_only(self, read_only):
        self._do("set_read_only", bool(read_only))

    def is_scratch(self):
        return bool(self._do("is_scratch"))

    def set_scratch(self, scratch):
        self._do("set_scratch", bool(scratch))

    def encoding(self):
        return self._do("encoding")

    def set_encoding(self, encoding_name):
        try:
            self._do("set_encoding", encoding_name)
        except ValueError as e:
            _host.log(str(e))

    def line_endings(self):
        return self._do("line_endings")

    def set_line_endings(self, line_ending_name):
        self._do("set_line_endings", line_ending_name)

    def size(self):
        return self._do("size") or 0

    def utf8_code_units(self, tp=None):
        return self._do("code_units", tp)[0]

    def utf16_code_units(self, tp=None):
        return self._do("code_units", tp)[1]

    def find_all_results(self):
        return [tuple(r[:3]) for r in self._do("find_all_results")]

    def find_all_results_with_text(self):
        return [tuple(r) for r in self._do("find_all_results")]

    def begin_edit(self, edit_token=0, cmd="", args=None):
        edit = Edit(self)
        # Some plugins call this in a `run_` and give on the edit they got.
        edit.edit_token = getattr(edit_token, "edit_token", edit_token)
        return edit

    def end_edit(self, edit):
        pass

    def is_in_edit(self):
        return False

    def insert(self, edit, pt, text):
        return self._do("insert", pt, text)

    def erase(self, edit, region):
        self._do("erase", region)

    def replace(self, edit, region, text):
        self._do("replace", region, text)

    def change_count(self):
        return self._do("change_count")

    def change_id(self):
        return (self.change_count(), 0, 0)

    def transform_region_from(self, region, change_id):
        return region

    def run_command(self, cmd, args=None):
        self._do("run_command", cmd, args)

    def sel(self):
        return self.selection

    def substr(self, x):
        return self._do("substr", x) or ""

    def find(self, pattern, start_pt, flags=0):
        try:
            return self._region("find", pattern, start_pt, int(flags))
        except ValueError:
            return Region(-1, -1)

    def find_all(self, pattern, flags=0, fmt=None, extractions=None, within=None):
        try:
            found = self._do("find_all", pattern, int(flags), fmt if extractions is not None else None, within)
        except ValueError:
            # The pattern is not right.
            return []
        if fmt is not None and extractions is not None:
            extractions.extend(found[1])
            found = found[0]
        return _regions(found)

    def settings(self):
        return Settings(self.view_id)

    def meta_info(self, key, pt):
        return self._do("meta_info", key, pt)

    def extract_tokens_with_scopes(self, region):
        return [(_region(r), s) for r, s in self._do("extract_tokens_with_scopes", region)]

    def extract_scope(self, pt):
        if pt < 0:
            return Region(pt, pt + 1)
        return self._region("extract_scope", pt)

    def expand_to_scope(self, pt, selector):
        if pt >= self.size():
            return None
        if pt < 0:
            r = self.expand_to_scope(0, selector)
            return r and Region(pt, max(r.b + pt, 0))
        for r in self.find_by_selector(selector):
            if r.contains(pt):
                return r
        return None

    def scope_name(self, pt):
        return self._do("scope_name", pt) or ""

    def context_backtrace(self, pt):
        found = self._do("context_backtrace", pt)
        return [ContextStackFrame(name, file, (line, column)) for name, file, line, column in found]

    def match_selector(self, pt, selector):
        return bool(self._do("match_selector", pt, selector))

    def score_selector(self, pt, selector):
        return self._do("score_selector", pt, selector)

    def find_by_selector(self, selector):
        return _regions(self._do("find_by_selector", selector))

    def style(self):
        return self._do("style") or {}

    def style_for_scope(self, scope):
        return self._do("style_for_scope", scope) or {}

    def indented_region(self, pt):
        return self._region("indented_region", pt)

    def indentation_level(self, pt):
        return self._do("indentation_level", pt)

    def has_non_empty_selection_region(self):
        return any(not r.empty() for r in self.sel())

    def lines(self, r):
        return _regions(self._do("lines", r))

    def split_by_newlines(self, r):
        return _regions(self._do("split_by_newlines", r))

    def line(self, x):
        return self._region("line", x)

    def full_line(self, x):
        return self._region("full_line", x)

    def word(self, x):
        return self._region("word", x)

    def classify(self, pt):
        return PointClassification(self._do("classify", pt) or 0)  # noqa: F821

    def find_by_class(self, pt, forward, classes, separators="", sub_word_separators=""):
        return self._do("find_by_class", pt, forward, int(classes), separators)

    def expand_by_class(self, x, classes, separators="", sub_word_separators=""):
        return self._region("expand_by_class", x, int(classes), separators)

    def rowcol(self, tp):
        return tuple(self._do("rowcol", tp))

    def rowcol_utf8(self, tp):
        return tuple(self._do("rowcol_utf8", tp))

    def rowcol_utf16(self, tp):
        return tuple(self._do("rowcol_utf16", tp))

    def text_point(self, row, col, *, clamp_column=False):
        return self._do("text_point", row, col, clamp_column)

    def text_point_utf8(self, row, col, *, clamp_column=False):
        return self._do("text_point_utf8", row, col)

    def text_point_utf16(self, row, col, *, clamp_column=False):
        return self._do("text_point_utf16", row, col)

    def visible_region(self):
        return self._region("visible_region")

    def show(self, location, show_surrounds=True, keep_to_left=False, animate=True):
        if isinstance(location, Selection):
            location = location[0]
        self._do("show", location)

    def show_at_center(self, location, animate=True):
        self._do("show_at_center", location)

    def viewport_position(self):
        return tuple(self._do("viewport_position"))

    def set_viewport_position(self, xy, animate=True):
        self._do("set_viewport_position", list(xy), bool(animate))

    def viewport_extent(self):
        return tuple(self._do("viewport_extent"))

    def layout_extent(self):
        return tuple(self._do("layout_extent"))

    def text_to_layout(self, tp):
        return tuple(self._do("text_to_layout", tp))

    def text_to_window(self, tp):
        return self.layout_to_window(self.text_to_layout(tp))

    def layout_to_text(self, xy):
        return self._do("layout_to_text", list(xy))

    def layout_to_window(self, xy):
        left, top = self.viewport_position()
        x, y = self._do("window_position")
        return (xy[0] - left + x, xy[1] - top + y)

    def window_to_layout(self, xy):
        left, top = self.viewport_position()
        x, y = self._do("window_position")
        return (xy[0] + left - x, xy[1] + top - y)

    def window_to_text(self, xy):
        return self.layout_to_text(self.window_to_layout(xy))

    def line_height(self):
        return self._do("line_height")

    def em_width(self):
        return self._do("em_width")

    def is_folded(self, sr):
        return any(f.contains(sr) or f.intersects(sr) for f in self.folded_regions())

    def folded_regions(self):
        return _regions(self._do("folded_regions"))

    def extract_completions(self, prefix, location=-1):
        return self._do("extract_completions", prefix, location)

    def clear_undo_stack(self):
        self._do("clear_undo_stack")

    def fold(self, x):
        return bool(self._do("fold", x))

    def unfold(self, x):
        return _regions(self._do("unfold", x))

    def add_regions(
        self, key, regions, scope="", icon="", flags=0, annotations=[], annotation_color="",
        on_navigate=None, on_close=None,
    ):
        # Older plugins leave out the icon.
        if isinstance(icon, int):
            icon, flags = "", icon
        self._do("add_regions", key, regions, scope, icon, int(flags), annotations)

    def get_regions(self, key):
        return _regions(self._do("get_regions", key))

    def erase_regions(self, key):
        self._do("erase_regions", key)

    def add_phantom(self, key, region, content, layout=LAYOUT_INLINE, on_navigate=None):
        p = Phantom(region, content, layout, on_navigate)
        p.id = _phantom_id()
        before = _phantoms.get((self.view_id, key), [])
        _where_now(self, before)
        _show_phantoms(self, key, before + [p])
        return p.id

    def erase_phantoms(self, key):
        _show_phantoms(self, key, [])

    def erase_phantom_by_id(self, pid):
        for (view, key), phantoms in list(_phantoms.items()):
            if view == self.view_id and any(p.id == pid for p in phantoms):
                _where_now(self, phantoms)
                _show_phantoms(self, key, [p for p in phantoms if p.id != pid])

    def query_phantom(self, pid):
        return self.query_phantoms([pid])

    def query_phantoms(self, pids):
        return _regions(self._do("query_phantoms", list(pids))) if pids else []

    def assign_syntax(self, syntax):
        try:
            self._do("assign_syntax", syntax.path if isinstance(syntax, Syntax) else syntax)
        except ValueError as e:
            _host.log(str(e))

    def set_syntax_file(self, syntax_file):
        self.assign_syntax(syntax_file)

    def syntax(self):
        return _syntax(self._do("syntax"))

    def _symbols(self):
        return [(_region(r), name, kind) for r, name, kind in self._do("symbols") or ()]

    def symbols(self):
        return [(r, name) for r, name, _ in self._symbols()]

    def get_symbols(self):
        return self.symbols()

    def indexed_symbols(self):
        return self.symbols()

    def indexed_references(self):
        return [(_region(r), name) for r, name in self._do("references")]

    def symbol_regions(self):
        syntax = self.syntax()
        return [
            SymbolRegion(name, r, syntax and syntax.name, SYMBOL_TYPE_DEFINITION, (kind, "", ""))
            for r, name, kind in self._symbols()
        ]

    indexed_symbol_regions = lambda self, type=0: self.symbol_regions()

    def set_status(self, key, value):
        self._do("set_status", key, str(value))

    def get_status(self, key):
        return self._do("get_status", key) or ""

    def erase_status(self, key):
        self._do("erase_status", key)

    def command_history(self, index, modifying_only=False):
        return tuple(self._do("command_history", index, bool(modifying_only)))

    def overwrite_status(self):
        return bool(self._do("overwrite_status"))

    def set_overwrite_status(self, value):
        self._do("set_overwrite_status", bool(value))

    def show_popup_menu(self, items, on_done, flags=0):
        window = self.window()
        if window:
            window.show_quick_panel(items, on_done)

    def show_popup(self, content, flags=0, location=-1, max_width=320, max_height=240, on_navigate=None, on_hide=None):
        with _Group("popup") as group:
            navigate, hide = _callback(_open_link(on_navigate, self), group), _callback(on_hide, group)
            self._do("show_popup", str(content), location, max_width, max_height, navigate, hide)

    def update_popup(self, content):
        self._do("update_popup", str(content))

    def is_popup_visible(self):
        return bool(self._do("is_popup_visible"))

    def hide_popup(self):
        self._do("hide_popup")

    def is_auto_complete_visible(self):
        return bool(self._do("is_auto_complete_visible"))

    def preserve_auto_complete_on_focus_lost(self):
        pass

    def export_to_html(self, regions=None, minihtml=False, enclosing_tags=False, font_size=True, font_family=True):
        if isinstance(regions, Region):
            regions = [regions]
        texts = [self.substr(r) for r in regions] if regions else [self.substr(Region(0, self.size()))]
        return "<pre>%s</pre>" % "\n".join(map(_html.escape, texts))


def _open_link(on_navigate, view):
    """Links to commands work without the plugin."""

    def navigate(href):
        if href.startswith("subl:"):
            name, _, args = _html.unescape(href[5:]).partition(" ")
            return view.run_command(name, decode_value(args) if args else None)
        if on_navigate:
            on_navigate(href)

    return navigate


def _image_error(*_):
    raise NotImplementedError("images cannot be shown")


# Names that only occur in hints about types.
ViewId = WindowId = BufferId = SheetId = int

import sublime_api  # noqa: E402, F401  Some use it from here.
