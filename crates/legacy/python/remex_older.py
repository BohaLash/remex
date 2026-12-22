"""Brings back what plugins expect of older versions of Python.

Modules that are gone are in `libraries`. The rest is added to the modules that
are still there when a plugin imports them, so that others cost nothing.
"""

import functools
import importlib
import importlib.abc
import importlib.machinery
import importlib.util
import json
import os
import re
import sys
import time
import warnings

patches = {}


def patch(name):
    def add(f):
        patches[name] = f
        return f

    return add


class Finder(importlib.abc.MetaPathFinder):
    def find_spec(self, name, path=None, target=None):
        f = patches.pop(name, None) or (patch_package_control if name.endswith(PACKAGE_CONTROL) else None)
        if f is None:
            return None
        for finder in sys.meta_path:
            spec = None if finder is self else finder.find_spec(name, path, target)
            if spec and spec.loader:
                spec.loader = Loader(spec.loader, f)
                return spec
        return None


class Loader(importlib.abc.Loader):
    def __init__(self, real, f):
        self.real, self.f = real, f

    def __getattr__(self, name):
        return getattr(self.real, name)

    def create_module(self, spec):
        return self.real.create_module(spec)

    def exec_module(self, module):
        self.real.exec_module(module)
        self.f(module)


def install():
    # Old code is full of what is now a warning.
    warnings.simplefilter("ignore", SyntaxWarning)
    warnings.simplefilter("ignore", DeprecationWarning)
    allow_async()
    sys.meta_path.insert(0, Finder())
    sys.meta_path.append(OldFinder())
    for name in [n for n in patches if n in sys.modules]:
        patches.pop(name)(sys.modules[name])


class OldFinder(importlib.abc.MetaPathFinder):
    """Asks finders made for Python before 3.12, such as that of old copies of
    `six` that packages bring."""

    def find_spec(self, name, path=None, target=None):
        for finder in sys.meta_path:
            if not hasattr(finder, "find_spec") and hasattr(finder, "find_module"):
                loader = finder.find_module(name, path)
                if loader:
                    return importlib.machinery.ModuleSpec(name, OldLoader(loader), is_package=True)
        return None


class OldLoader(importlib.abc.Loader):
    def __init__(self, real):
        self.real = real

    def create_module(self, spec):
        return self.real.load_module(spec.name)

    def exec_module(self, module):
        pass


def allow_async():
    """Until Python 3.7 `async` and `await` were names like others. Letters that
    only look the same make them names again, and are the same to Python."""
    loader = importlib.machinery.SourceFileLoader
    real = loader.source_to_code

    def source_to_code(self, data, *args, **options):
        try:
            return real(self, data, *args, **options)
        except SyntaxError:
            other = async_as_name(data)
            if other is None:
                raise
        return real(self, other, *args, **options)

    loader.source_to_code = source_to_code


def async_as_name(data):
    import io
    import tokenize

    try:
        text = importlib.util.decode_source(data)
        tokens = [t for t in tokenize.generate_tokens(io.StringIO(text).readline) if t.string.strip()]
    except (SyntaxError, UnicodeDecodeError, tokenize.TokenError):
        return None
    lines = text.splitlines(True)
    after = {"async": ("def", "for", "with"), "await": ()}
    pairs = list(zip(tokens, tokens[1:]))
    if any(t.string == "async" and n.string == "def" for t, n in pairs):
        after.pop("await")
    names = [t for t, n in pairs if t.string in after and n.string not in after[t.string]]
    for t in reversed([t for t in names if t.type == tokenize.NAME]):
        row, column = t.start
        line = lines[row - 1]
        lines[row - 1] = line[:column] + "\uff41" + line[column + 1 :]
    return "".join(lines) if names else None


def add(module, **names):
    for name, value in names.items():
        if not hasattr(module, name):
            setattr(module, name, value)


@patch("builtins")
def _(m):
    """Files could be opened with `U`, which is how all are read now. And
    plugins count on a folder for each package in the cache."""
    real = m.open

    @functools.wraps(real)
    def open(file, mode="r", *args, **options):
        if isinstance(mode, str) and "U" in mode:
            mode = mode.replace("U", "") or "r"
        try:
            return real(file, mode, *args, **options)
        except FileNotFoundError:
            if mode[0] == "r" or not isinstance(file, str) or not in_cache(file):
                raise
            os.makedirs(os.path.dirname(file), exist_ok=True)
            return real(file, mode, *args, **options)

    def in_cache(file):
        sublime = sys.modules.get("sublime")
        return sublime and os.path.abspath(file).startswith(os.path.join(sublime.cache_path(), ""))

    m.open = open


@patch("urllib")
def _(m):
    """Its modules are used without being imported, as others did that."""
    m.__getattr__ = lambda name: submodule("urllib", name, ("error", "parse", "request", "response"))


def submodule(package, name, known):
    if name not in known:
        raise AttributeError("module %r has no attribute %r" % (package, name))
    return importlib.import_module(package + "." + name)


@patch("collections")
def _(m):
    real = m.namedtuple

    @functools.wraps(real)
    def namedtuple(typename, field_names, *old, verbose=False, module=None, **options):
        # Both options could be given by position.
        if len(old) > 1:
            options["rename"] = old[1]
        module = module or sys._getframe(1).f_globals.get("__name__", "__main__")
        return real(typename, field_names, module=module, **options)

    m.namedtuple = namedtuple
    abc = importlib.import_module("collections.abc")
    add(m, **{n: getattr(abc, n) for n in abc.__all__})


@patch("time")
def _(m):
    add(m, clock=time.perf_counter)


@patch("sys")
def _(m):
    add(m, setcheckinterval=lambda n: None, getcheckinterval=lambda: 100)


@patch("json")
def _(m):
    loads = json.loads

    def loads_with_encoding(s, encoding=None, **options):
        return loads(s, **options)

    m.loads = loads_with_encoding


@patch("re")
def _(m):
    """Flags like `(?i)` had to be anywhere, and now have to come first."""
    compile = m._compile

    def compile_older(pattern, flags):
        if isinstance(pattern, str):
            # It had no meaning for text, and is an error now.
            flags = int(flags) & ~int(m.LOCALE)
        try:
            return compile(pattern, flags)
        except m.error as e:
            if "global flags not at the start" in str(e):
                return compile_older(flags_first(pattern), flags)
            if "bad escape" not in str(e) or e.pos is None or e.pos + 1 >= len(pattern):
                raise
            # A letter without a meaning was the letter itself.
            return compile_older(pattern[: e.pos] + pattern[e.pos + 1 :], flags)

    m._compile = compile_older
    if not hasattr(m, "_compile_template"):
        return
    template = m._compile_template

    def template_older(pattern, text):
        try:
            return template(pattern, text)
        except m.error as e:
            if "bad escape" not in str(e) or e.pos is None or e.pos + 1 >= len(text):
                raise
            # It stayed as it was in what comes in the place of a match.
            back = text[e.pos : e.pos + 1]
            return template_older(pattern, text[: e.pos] + back + text[e.pos :])

    m._compile_template = template_older


def flags_first(pattern):
    empty = pattern[:0]
    text = pattern if isinstance(pattern, str) else pattern.decode("latin-1")
    flags, out, i, inside = "", "", 0, False
    while i < len(text):
        found = None if inside else re.compile(r"\(\?([aiLmsux]+)\)").match(text, i)
        if found:
            flags, i = flags + found.group(1), found.end()
            continue
        size = 2 if text[i] == "\\" else 1
        inside = text[i] == "[" or (inside and text[i] != "]")
        out, i = out + text[i : i + size], i + size
    out = "(?%s)%s" % ("".join(sorted(set(flags))), out)
    return out if isinstance(empty, str) else out.encode("latin-1")


@patch("threading")
def _(m):
    add(m.Thread, isAlive=m.Thread.is_alive)


@patch("importlib")
def _(m):
    def find_loader(name, path=None):
        spec = importlib.util.find_spec(name)
        return spec and spec.loader

    add(m, find_loader=find_loader)


@patch("importlib.util")
def _(m):
    """Decorators of loaders, whose work Python does itself by now."""

    def module_for_loader(f):
        @functools.wraps(f)
        def load(self, name, *args, **kw):
            module = sys.modules.get(name) or m.module_from_spec(importlib.machinery.ModuleSpec(name, self))
            sys.modules[name] = module
            return f(self, module, *args, **kw)

        return load

    add(m, module_for_loader=module_for_loader, set_package=lambda f: f, set_loader=lambda f: f)


@patch("typing")
def _(m):
    """Two modules that were inside this one."""
    for name, parts in (("io", ("IO", "TextIO", "BinaryIO")), ("re", ("Pattern", "Match"))):
        inner = type(sys)("typing." + name)
        add(inner, **{part: getattr(m, part) for part in parts})
        sys.modules.setdefault(inner.__name__, inner)
    m.__path__ = []


@patch("xml.etree.ElementTree")
def _(m):
    """The fast classes take no new methods, so elements get another class."""
    if hasattr(m.Element, "getiterator"):
        return
    real = m.Element

    class Element(real):
        def getiterator(self, tag=None):
            return list(self.iter(tag))

        def getchildren(self):
            return list(self)

    builder, parser = m.TreeBuilder, m.XMLParser

    class TreeBuilder(builder):
        def __init__(self, element_factory=None, **options):
            super().__init__(element_factory or Element, **options)
            self.plain = lambda: builder(element_factory or Element, **options)

    class XMLParser(parser):
        def __init__(self, *, target=None, encoding=None):
            # Events only work with the builder of Python itself.
            target = target.plain() if type(target) is TreeBuilder else target or builder(Element)
            super().__init__(target=target, encoding=encoding)

    def sub_element(parent, tag, attrib={}, **extra):
        element = Element(tag, attrib, **extra)
        parent.append(element)
        return element

    m.Element, m.SubElement, m.TreeBuilder, m.XMLParser = Element, sub_element, TreeBuilder, XMLParser
    m.ElementTree.getiterator = lambda self, tag=None: list(self.iter(tag))


@patch("importlib.abc")
def _(m):
    add(m, Finder=type("Finder", (), {}), PyLoader=type("PyLoader", (m.Loader,), {}))


@patch("pkgutil")
def _(m):
    def find_loader(name):
        spec = importlib.util.find_spec(name)
        return spec and spec.loader

    add(m, find_loader=find_loader, get_loader=find_loader)


@patch("html.parser")
def _(m):
    import html

    add(m.HTMLParser, unescape=staticmethod(html.unescape))
    add(m, HTMLParseError=type("HTMLParseError", (Exception,), {}))


@patch("inspect")
def _(m):
    import collections

    ArgSpec = collections.namedtuple("ArgSpec", "args varargs keywords defaults")
    add(m, ArgSpec=ArgSpec, getargspec=lambda f: ArgSpec(*m.getfullargspec(f)[:4]))

    def formatargspec(
        args, varargs=None, varkw=None, defaults=None, kwonlyargs=(), kwonlydefaults=None, annotations=None,
        formatarg=str, formatvarargs=lambda x: "*" + x, formatvarkw=lambda x: "**" + x,
        formatvalue=lambda x: "=" + repr(x), **_,
    ):
        first = len(args) - len(defaults or ())
        out = [formatarg(a) + (formatvalue(defaults[i - first]) if i >= first else "") for i, a in enumerate(args)]
        if varargs:
            out.append(formatvarargs(varargs))
        elif kwonlyargs:
            out.append("*")
        known = kwonlydefaults or {}
        out += [formatarg(a) + (formatvalue(known[a]) if a in known else "") for a in kwonlyargs]
        return "(%s)" % ", ".join(out + ([formatvarkw(varkw)] if varkw else []))

    add(m, formatargspec=formatargspec)


@patch("webbrowser")
def _(m):
    import shutil

    add(m, _iscommand=lambda command: bool(shutil.which(command)))


@patch("base64")
def _(m):
    add(m, encodestring=m.encodebytes, decodestring=m.decodebytes)


@patch("_weakrefset")
def _(m):
    class _IterationGuard:
        """Puts off removals from a set while someone goes through it."""

        def __init__(self, weakcontainer):
            self.container = weakref.ref(weakcontainer)

        def __enter__(self):
            container = self.container()
            if container is not None and hasattr(container, "_iterating"):
                container._iterating.add(self)
            return self

        def __exit__(self, *_):
            container = self.container()
            if container is not None and hasattr(container, "_iterating"):
                container._iterating.discard(self)
                if not container._iterating:
                    container._commit_removals()

    import weakref

    add(m, _IterationGuard=_IterationGuard)


@patch("fractions")
def _(m):
    import math

    add(m, gcd=math.gcd)


@patch("locale")
def _(m):
    add(m, format=lambda f, val, grouping=False, monetary=False: m.format_string(f, val, grouping, monetary))


@patch("plistlib")
def _(m):
    def with_file(path, mode, f):
        if hasattr(path, "read") or hasattr(path, "write"):
            return f(path)
        with open(path, mode) as file:
            return f(file)

    add(
        m,
        readPlist=lambda path, **options: with_file(path, "rb", lambda file: m.load(file, **options)),
        writePlist=lambda value, path: with_file(path, "wb", lambda file: m.dump(value, file)),
        readPlistFromBytes=m.loads,
        writePlistToBytes=m.dumps,
        Data=bytes,
    )


@patch("configparser")
def _(m):
    add(m, SafeConfigParser=m.ConfigParser)
    add(m.RawConfigParser, readfp=lambda self, f, source=None: self.read_file(f, source))


@patch("ssl")
def _(m):
    def wrap_socket(
        sock, keyfile=None, certfile=None, server_side=False, cert_reqs=m.CERT_NONE, ssl_version=None,
        ca_certs=None, do_handshake_on_connect=True, suppress_ragged_eofs=True, ciphers=None,
    ):
        context = m.SSLContext(m.PROTOCOL_TLS_SERVER if server_side else m.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = cert_reqs
        if ca_certs:
            context.load_verify_locations(ca_certs)
        if certfile:
            context.load_cert_chain(certfile, keyfile)
        if ciphers:
            context.set_ciphers(ciphers)
        return context.wrap_socket(sock, server_side, do_handshake_on_connect, suppress_ragged_eofs)

    add(m, wrap_socket=wrap_socket)


@patch("asyncio")
def _(m):
    import types

    add(m, coroutine=types.coroutine)
    if sys.version_info >= (3, 14):
        # It made a loop for those who had none.
        get = m.get_event_loop

        def get_event_loop():
            try:
                return get()
            except RuntimeError:
                loop = m.new_event_loop()
                m.set_event_loop(loop)
                return loop

        m.get_event_loop = m.events.get_event_loop = get_event_loop

    if sys.version_info >= (3, 10):
        for name in ("gather", "wait", "wait_for", "sleep"):
            setattr(m, name, with_loop(m, getattr(m, name)))
    if sys.version_info >= (3, 12):
        m.BaseEventLoop.__init_subclass__ = classmethod(lambda cls, **_: runs_callbacks(m, cls))


def with_loop(m, f):
    """Lets a function of asyncio take the argument `loop` again."""

    @functools.wraps(f)
    def call(*args, loop=None, **kw):
        if loop is None:
            return f(*args, **kw)
        before = m._get_running_loop()
        m._set_running_loop(loop)
        try:
            if f.__name__ == "wait":
                args = ([m.ensure_future(x, loop=loop) for x in args[0]],) + args[1:]
            return f(*args, **kw)
        finally:
            m._set_running_loop(before)

    return call


def runs_callbacks(m, cls):
    """Tasks demand that their loop is the running one. Loops that plugins make
    of `set_timeout` never say that they run."""

    def scheduling(f, at):
        @functools.wraps(f)
        def schedule(self, *args, **kw):
            callback = args[at]

            def run(*a):
                before = m._get_running_loop()
                m._set_running_loop(self)
                try:
                    return callback(*a)
                finally:
                    m._set_running_loop(before)

            return f(self, *args[:at], run, *args[at + 1:], **kw)

        return schedule

    # The loops of Python itself do so in `run_forever`.
    if cls.__module__.partition(".")[0] == "asyncio" or "run_forever" in vars(cls):
        return
    for name, at in (("call_soon", 0), ("call_soon_threadsafe", 0), ("call_later", 1), ("call_at", 1)):
        if name in vars(cls):
            setattr(cls, name, scheduling(vars(cls)[name], at))


@patch("ast")
def _(m):
    def of(name, kinds):
        class Kind(type):
            def __instancecheck__(cls, node):
                return isinstance(node, m.Constant) and type(node.value) in kinds

        return Kind(name, (m.Constant,), {"__new__": lambda cls, *a, **k: m.Constant(*a, **k)})

    kinds = {
        "Num": (int, float, complex),
        "Str": (str,),
        "Bytes": (bytes,),
        "NameConstant": (bool, type(None)),
        "Ellipsis": (type(...),),
    }
    if not hasattr(m, "Num"):
        add(m, **{name: of(name, kind) for name, kind in kinds.items()})
        m.Constant.n = m.Constant.s = property(lambda node: node.value)
        # Visitors have methods for the old names.
        visit = m.NodeVisitor.visit_Constant if hasattr(m.NodeVisitor, "visit_Constant") else None

        def visit_constant(self, node):
            for name, kind in kinds.items():
                method = getattr(self, "visit_" + name, None)
                if method and type(node.value) in kind:
                    return method(node)
            return visit(self, node) if visit else self.generic_visit(node)

        m.NodeVisitor.visit_Constant = visit_constant


# Package Control knows this Python since 4.2.8. Older versions have to work at
# least until they have updated themselves.

PACKAGE_CONTROL = ".package_control.library"


def patch_package_control(m):
    current = "%d.%d" % sys.version_info[:2]
    sys_path = importlib.import_module(m.__name__.rpartition(".")[0] + ".sys_path")
    if current in sys_path.lib_paths():
        return
    folder = os.path.join(sys_path.data_path(), "Lib", "python" + current.replace(".", ""))
    sys_path.lib_paths = lambda: {current: folder}
    m.BUILTIN_LIBRARIES.setdefault(current, {"enum", "pathlib", "typing"})
    start = m.Library.__init__
    m.Library.__init__ = lambda self, name, python_version: start(self, name, current)
    wheel = m.distinfo.DistInfoDir.generate_wheel
    m.distinfo.DistInfoDir.generate_wheel = staticmethod(lambda _, specific: wheel("3.13", specific))
