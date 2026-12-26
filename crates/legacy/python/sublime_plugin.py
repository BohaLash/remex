"""The classes that plugins for Sublime Text are made of."""

import importlib
import os
import re
import sys
import traceback

import remex_convert
import remex_host
import remex_older
import sublime

application_commands, window_commands, text_commands = {}, {}, {}
listeners, view_event_listener_classes, text_change_classes = [], [], []
view_event_listeners, text_change_listeners = {}, {}
# Lists of the same, which some plugins read or add to.
application_command_classes, window_command_classes, text_command_classes = [], [], []
all_command_classes = [application_command_classes, window_command_classes, text_command_classes]
text_change_listener_callbacks = {
    name + suffix for name in ("on_text_changed", "on_revert", "on_reload") for suffix in ("", "_async")
}
# What each module brought, to take it away before it is loaded again.
modules = {}
# Listeners by event. Plugins keep parts of this, so it always stays the same.
all_callbacks = {
    name: []
    for name in """on_init on_exit on_new on_new_async on_associate_buffer on_associate_buffer_async on_clone
    on_clone_async on_load on_load_async on_reload on_reload_async on_revert on_revert_async on_pre_move
    on_post_move on_post_move_async on_pre_close on_close on_pre_save on_pre_save_async on_post_save
    on_post_save_async on_modified on_modified_async on_selection_modified on_selection_modified_async
    on_activated on_activated_async on_deactivated on_deactivated_async on_query_context on_query_completions
    on_hover on_text_command on_window_command on_post_text_command on_post_window_command on_new_window
    on_new_window_async on_pre_close_window on_new_project on_new_project_async on_load_project
    on_load_project_async on_pre_save_project on_post_save_project on_post_save_project_async
    on_pre_close_project on_activated_project""".split()
}


# What input handlers get as the event of a key.
NO_MOUSE = {"modifier_keys": {}}


class CommandInputHandler:
    def name(self):
        return command_name(type(self).__name__, "_input_handler")

    def next_input(self, args):
        return None

    def placeholder(self):
        return ""

    def initial_text(self):
        return ""

    def initial_selection(self):
        return []

    def preview(self, arg):
        return ""

    def validate(self, arg):
        return True

    def cancel(self):
        pass

    def confirm(self, arg):
        pass

    def want_event(self):
        return False

    # The editor calls the methods that end with a line. Some plugins replace
    # these, and others call them.
    def create_input_handler_(self, args):
        return self.next_input(args)

    def preview_(self, value):
        return self.preview(value)

    def validate_(self, value, event=None):
        return self.validate(value, event or NO_MOUSE) if self.want_event() else self.validate(value)

    def cancel_(self):
        self.cancel()

    def confirm_(self, value, event=None):
        if self.want_event():
            self.confirm(value, event or NO_MOUSE)
        else:
            self.confirm(value)


class BackInputHandler(CommandInputHandler):
    def name(self):
        return "_Back"


class TextInputHandler(CommandInputHandler):
    def description(self, text):
        return text


class ListInputHandler(CommandInputHandler):
    def list_items(self):
        return []

    def description(self, value, text):
        return text


class Command:
    def name(self):
        return command_name(type(self).__name__, "_command")

    def is_enabled(self, **args):
        return True

    def is_visible(self, **args):
        return True

    def is_checked(self, **args):
        return False

    def description(self, **args):
        return ""

    def want_event(self):
        return False

    def input(self, args):
        return None

    def input_description(self):
        return ""

    def filter_args(self, args):
        if args and "event" in args and not self.want_event():
            args = {k: v for k, v in args.items() if k != "event"}
        return args

    def is_enabled_(self, args=None):
        return ask(self.is_enabled, self.filter_args(args))

    def is_visible_(self, args=None):
        return ask(self.is_visible, self.filter_args(args))

    def is_checked_(self, args=None):
        return ask(self.is_checked, self.filter_args(args))

    def description_(self, args=None):
        try:
            return self.description(**(self.filter_args(args) or {})) or ""
        except TypeError:
            return ""

    def create_input_handler_(self, args):
        return self.input(args)

    def run_(self, edit_token, args=None):
        args = self.filter_args(args) or {}
        try:
            return self.run(**args)
        except TypeError as e:
            ask_missing(self, args, e)


def ask(f, args):
    """Many commands forget that these get the arguments, too."""
    try:
        return f(**(args or {}))
    except TypeError:
        return f()


def ask_missing(command, args, error):
    """Arguments that are missing may be asked for."""
    if "required positional argument" not in str(error) and "required keyword-only" not in str(error):
        raise error
    handler = command.create_input_handler_(args)
    if handler is None:
        raise error
    ask_input(command, command.name(), dict(args), handler, [])


class ApplicationCommand(Command):
    def run(self, **args):
        pass

    # Its own, for commands that are of two kinds.
    run_ = Command.run_


class WindowCommand(Command):
    def __init__(self, window):
        self.window = window

    def run(self, **args):
        pass

    run_ = Command.run_


class TextCommand(Command):
    def __init__(self, view):
        self.view = view

    def run(self, edit, **args):
        pass

    def run_(self, edit_token, args=None):
        args = self.filter_args(args) or {}
        edit = self.view.begin_edit(edit_token, "", args)
        try:
            return self.run(edit, **args)
        except TypeError as e:
            ask_missing(self, args, e)
        finally:
            self.view.end_edit(edit)


class EventListener:
    pass


class ViewEventListener:
    @classmethod
    def is_applicable(cls, settings):
        return True

    @classmethod
    def applies_to_primary_view_only(cls):
        return True

    def __init__(self, view):
        self.view = view


class TextChangeListener:
    @classmethod
    def is_applicable(cls, buffer):
        return True

    def __init__(self):
        self.buffer = None

    def attach(self, buffer):
        self.buffer = buffer
        text_change_listeners.setdefault(buffer.id(), []).append(self)
        tell()

    def detach(self):
        if self.buffer is not None:
            attached = text_change_listeners.get(self.buffer.id(), [])
            if self in attached:
                attached.remove(self)
        self.buffer = None

    def is_attached(self):
        return self.buffer is not None


WORDS = re.compile(r"[A-Z]+(?=[A-Z][a-z])|[A-Z]?[^A-Z]+|[A-Z]+(?:[0-9][^A-Z]*)?")


def command_name(name, suffix):
    """`ToggleHTMLTagsCommand` is `toggle_html_tags`."""
    name = "_".join("_".join(WORDS.findall(part)) for part in re.sub("_$", "", name).split("_")).lower()
    return name[: -len(suffix)] if name.endswith(suffix) else name


def unload_module(name):
    old = modules.pop(name, None)
    if not old:
        return
    module, classes = old
    hook = getattr(module, "plugin_unloaded", None) or getattr(module, "unload_handler", None)
    if hook:
        remex_host.guarded(hook)
    for commands in (application_commands, window_commands, text_commands):
        for key in [k for k, c in commands.items() if (c if isinstance(c, type) else type(c)) in classes]:
            del commands[key]
    for known in all_command_classes:
        known[:] = [c for c in known if c not in classes]
    for own in instances.values():
        for key in [k for k, c in own.items() if type(c) in classes]:
            del own[key]
    listeners[:] = [x for x in listeners if type(x) not in classes]
    for known in (view_event_listener_classes, text_change_classes):
        known[:] = [c for c in known if c not in classes]
    for attached in view_event_listeners.values():
        attached[:] = [x for x in attached if type(x) not in classes]
    for attached in text_change_listeners.values():
        attached[:] = [x for x in attached if type(x) not in classes]


def load(name):
    # In Sublime Text 2 plugins were loaded in their folder, which old ones ask
    # for by `os.getcwd()`.
    before = os.getcwd()
    folder = os.path.join(remex_host.folders, name.partition(".")[0].replace(remex_host.DOT, "."))
    if os.path.isdir(folder):
        os.chdir(folder)
    try:
        return load_here(name)
    finally:
        os.chdir(before)
        remex_older.BareFinder.forget()


def load_here(name):
    while True:
        try:
            if name in sys.modules:
                return importlib.reload(sys.modules[name])
            importlib.invalidate_caches()
            return importlib.import_module(name)
        except (ImportError, NameError) as e:
            if not remex_convert.is_old(e):
                raise


def reload_plugin(name, tell=True):
    """Loads the module of a plugin, again if it is loaded already."""
    unload_module(name)
    try:
        module = load(name)
    except BaseException:
        remex_host.log("the plugin %s did not load:\n%s" % (name, traceback.format_exc()))
        if tell:
            globals()["tell"]()
        return
    classes = set()
    base = {Command, ApplicationCommand, WindowCommand, TextCommand, EventListener, ViewEventListener}
    base.add(TextChangeListener)
    for c in list(vars(module).values()):
        if not isinstance(c, type) or c in base or c in classes or c.__module__.startswith("Default."):
            continue
        if c.__module__ != name and any(c in owned for m, owned in modules.values()):
            continue
        try:
            register(c, classes)
        except BaseException:
            remex_host.log(traceback.format_exc())
    modules[name] = (module, classes)
    # Plugins find their own listeners and commands by this.
    module.plugins = module.__plugins__ = [x for x in (*listeners, *application_commands.values()) if type(x) in classes]
    loaded = getattr(module, "plugin_loaded", None)
    if loaded:
        remex_host.main_loop.put(loaded)
    if tell:
        globals()["tell"]()
        remex_host.main_loop.put(lambda: greet(classes))


def greet(classes=None):
    """Tells listeners that are new, or only those of some classes, about the
    views that are already there."""

    def new(event, view):
        for f, args in list(each_listener(event, view)):
            if classes is None or type(f.__self__) in classes:
                yield f, args

    views = [v for w in sublime.windows() for v in w.views(include_transient=True)]
    for f, _ in new("on_init", None):
        remex_host.guarded(f, views)
    for v in views:
        for f, args in new("on_init", v):
            if isinstance(f.__self__, ViewEventListener):
                remex_host.guarded(f, *args)
    window = sublime.active_window()
    view = window and window.active_view()
    if view is not None:
        for suffix in ("", "_async"):
            for f, args in new("on_activated" + suffix, view):
                run(f, args, suffix)


def register(c, classes):
    if issubclass(c, Command):
        # An object that was not made properly could complain when it goes.
        plain = c.name is Command.name
        name = command_name(c.__name__, "_command") if plain else c.__new__(c).name()
        if issubclass(c, ApplicationCommand):
            application_commands[name] = c()
            classes.add(type(application_commands[name]))
        # A class can be more than one of them.
        if issubclass(c, WindowCommand):
            window_commands[name] = c
        if issubclass(c, TextCommand):
            text_commands[name] = c
        classes.add(c)
    elif issubclass(c, EventListener):
        listeners.append(c())
        classes.add(c)
    elif issubclass(c, ViewEventListener):
        view_event_listener_classes.append(c)
        classes.add(c)
        for w in sublime.windows():
            for v in w.views(include_transient=True):
                attach(v, [c])
    elif issubclass(c, TextChangeListener):
        text_change_classes.append(c)
        classes.add(c)
        for w in sublime.windows():
            for v in w.views(include_transient=True):
                attach_changes(v)


def tell():
    """Tells the editor which commands and events there are now."""
    for known in all_callbacks.values():
        known.clear()
    for x in listeners:
        for name in dir(type(x)):
            if name.startswith("on_"):
                all_callbacks.setdefault(name, []).append(x)
    names = {name for name, known in all_callbacks.items() if known}
    for c in view_event_listener_classes:
        names.update(n for n in dir(c) if n.startswith("on_"))
    if text_change_classes or any(text_change_listeners.values()):
        names.add("on_text_changed")
    for own, known in zip(all_command_classes, (application_commands, window_commands, text_commands)):
        kinds = [c if isinstance(c, type) else type(c) for c in known.values()]
        for c in own:
            if c not in kinds:
                register(c, set())
                kinds.append(c)
        own[:] = kinds
    commands = {}
    for kind, known in (("window", window_commands), ("text", text_commands), ("app", application_commands)):
        for name, c in known.items():
            t = c if isinstance(c, type) else type(c)
            asks = any(getattr(t, f) is not getattr(Command, f) for f in QUESTIONS)
            commands[name] = [kind, asks]
    remex_host.send(["x", "plugins", commands, sorted(names), sorted(modules)])


# Requests of the editor

QUESTIONS = ("is_enabled", "is_visible", "is_enabled_", "is_visible_")


# Commands keep what they store on themselves, for each view or window.
instances = {}


def instance(name, window, view):
    """The command of a name for a view or window."""
    if name in text_commands:
        cls, owner = text_commands[name], None if view is None else sublime.View(view)
    elif name in window_commands:
        cls, owner = window_commands[name], None if window is None else sublime.Window(window)
    else:
        return application_commands.get(name)
    if owner is None:
        return None
    own = instances.setdefault((type(owner), owner.id()), {})
    if type(own.get(name)) is not cls:
        own[name] = cls(owner)
    return own[name]


def run_command(name, window, view, args):
    command = instance(name, window, view)
    if command is not None and command.is_enabled_(args):
        command.run_(1, args)


def ask_input(command, name, args, handler, done):
    view = getattr(command, "view", None)
    window = getattr(command, "window", None) or (view.window() if view else None) or sublime.active_window()

    def finish(value):
        handler.confirm_(value)
        args[handler.name()] = value
        following = handler.create_input_handler_(args) or command.create_input_handler_(args)
        if following is not None and following.name() not in args:
            return ask_input(command, name, args, following, done + [handler])
        (view or window).run_command(name, args)

    if isinstance(handler, ListInputHandler):
        items = handler.list_items()
        start = 0
        if isinstance(items, tuple):
            items, start = items
        shown, values = [], []
        for item in items:
            if isinstance(item, sublime.ListInputItem):
                shown.append(sublime.QuickPanelItem(item.text, item.details, item.annotation, item.kind))
                values.append(item.value)
            elif isinstance(item, (tuple, list)):
                shown.append(str(item[0]))
                values.append(item[1])
            else:
                shown.append(str(item))
                values.append(item)

        def pick(i):
            if i < 0:
                return handler.cancel_()
            if handler.validate_(values[i]):
                finish(values[i])

        def highlight(i):
            if 0 <= i < len(values):
                handler.preview_(values[i])

        window.show_quick_panel(shown, pick, 0, start, highlight, handler.placeholder())
    else:

        def enter(text):
            if handler.validate_(text):
                finish(text)
            else:
                ask_input(command, name, args, handler, done)

        window._input(
            handler.placeholder() or handler.name(), handler.initial_text(), enter, handler.preview_, handler.cancel_
        )


def is_enabled(name, window, view, args):
    command = instance(name, window, view)
    if command is None:
        return False
    return bool(command.is_enabled_(args)) and command.is_visible_(args) is not False


def attach(view, classes):
    """Makes the listeners for a view."""
    if not view.is_valid():
        return
    known = view_event_listeners.setdefault(view.id(), [])
    for c in classes:
        if any(type(x) is c for x in known):
            continue
        if c.applies_to_primary_view_only() and not view.is_primary():
            continue
        if view.element() is None and c.is_applicable(view.settings()):
            known.append(c(view))


def check_view_event_listeners(view):
    """Some plugins call this for views that they have opened."""
    attach(view, view_event_listener_classes)


def find_view_event_listener(view, cls):
    check_view_event_listeners(view)
    return next((x for x in view_event_listeners.get(view.id(), ()) if type(x) is cls), None)


def attach_changes(view):
    buffer = view.buffer()
    known = text_change_listeners.setdefault(buffer.id(), [])
    for c in text_change_classes:
        if not any(type(x) is c for x in known) and c.is_applicable(buffer):
            # Plugins have their own `attach`, to know about it.
            c().attach(buffer)


def each_listener(event, view):
    for x in all_callbacks.get(event, ()):
        yield getattr(x, event), (view,)
    if view is not None and view_event_listener_classes:
        attach(view, view_event_listener_classes)
        for x in view_event_listeners.get(view.id(), ()):
            f = getattr(x, event, None)
            if f:
                yield f, ()


WINDOW_EVENTS = {
    "on_new_window", "on_pre_close_window", "on_load_project", "on_post_save_project",
    "on_post_window_command", "on_window_command",
}


def event(name, target, *args):
    if name in WINDOW_EVENTS:
        subject = sublime.Window(target) if target is not None else None
        for suffix in ("", "_async"):
            for x in all_callbacks.get(name + suffix, ()):
                run(getattr(x, name + suffix), (subject,) + args, suffix)
        return
    if name == "on_exit":
        for x in all_callbacks.get(name, ()):
            remex_host.guarded(x.on_exit)
        for m in list(modules):
            unload_module(m)
        return
    view = sublime.View(target) if target is not None else None
    # First, as other listeners look for these, maybe at once in their thread.
    if view is not None and text_change_classes and name in ("on_new", "on_load", "on_activated"):
        attach_changes(view)
    for suffix in ("", "_async"):
        for f, first in list(each_listener(name + suffix, view)):
            run(f, first + args, suffix)
    if name == "on_close" and view is not None:
        view_event_listeners.pop(view.id(), None)
        instances.pop((sublime.View, view.id()), None)


def run(f, args, suffix):
    if suffix:
        remex_host.async_loop.put(lambda: remex_host.guarded(f, *args))
    else:
        remex_host.guarded(f, *args)


def text_changed(buffer, changes):
    changes = [
        sublime.TextChange(sublime.HistoricPosition(*a), sublime.HistoricPosition(*b), n8, n16, text)
        for a, b, n8, n16, text in changes
    ]
    for x in list(text_change_listeners.get(buffer, ())):
        if hasattr(x, "on_text_changed"):
            remex_host.guarded(x.on_text_changed, changes)
        if hasattr(x, "on_text_changed_async"):
            remex_host.async_loop.put(lambda x=x: x.on_text_changed_async(changes))


def query_context(view, key, operator, operand, match_all):
    for f, first in each_listener("on_query_context", sublime.View(view)):
        answer = remex_host.guarded(f, *first, key, operator, operand, match_all)
        if answer is not None:
            return bool(answer)
    return None


def rewrite(kind, target, name, args):
    """Lets listeners replace a command before it runs."""
    event = "on_text_command" if kind == "text" else "on_window_command"
    if kind == "text":
        found = each_listener(event, sublime.View(target))
    else:
        found = ((getattr(x, event), (sublime.Window(target),)) for x in all_callbacks.get(event, ()))
    for f, first in found:
        new = remex_host.guarded(f, *first, name, args)
        if new:
            return new if isinstance(new, (tuple, list)) else (new, None)
    return None


def query_completions(view, prefix, locations, request):
    for f, first in each_listener("on_query_completions", sublime.View(view)):
        found = remex_host.guarded(f, *first, prefix, locations)
        if found is None:
            continue
        flags = 0
        if isinstance(found, sublime.CompletionList):
            found.attach_to(request)
            continue
        if isinstance(found, tuple) and len(found) == 2 and isinstance(found[1], int):
            found, flags = found
        if found is not None and not hasattr(found, "__iter__"):
            # Some answer with `False` for nothing.
            continue
        sublime.send_completions(request, found, flags)


def hover(view, point, zone):
    for suffix in ("", "_async"):
        for f, first in list(each_listener("on_hover" + suffix, sublime.View(view))):
            run(f, first + (point, zone), suffix)


def settings_changed(view):
    sublime.settings_changed(view)
    if view is not None:
        # Listeners may apply to a view now, or no longer.
        v = sublime.View(view)
        known = view_event_listeners.get(view)
        if known:
            known[:] = [x for x in known if type(x).is_applicable(v.settings())]


def description(name, window, view, args):
    """What a menu shows for a command if it has no caption itself."""
    command = instance(name, window, view)
    return "" if command is None else str(command.description_(args) or "")


requests = {
    "run": run_command,
    "is_enabled": is_enabled,
    "description": description,
    "event": event,
    "text_changed": text_changed,
    "context": query_context,
    "rewrite": rewrite,
    "completions": query_completions,
    "hover": hover,
    "settings_changed": settings_changed,
}
