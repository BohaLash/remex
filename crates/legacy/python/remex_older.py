"""Brings back what plugins expect of older versions of Python.

Modules that are gone are in `libraries`. The rest is added to the modules that
are still there when a plugin imports them, so that others cost nothing.
"""

import ast
import copy
import dis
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

import remex_convert
import remex_host
import remex_python2

patches = {}
# Modules that have another name now, by the old one.
older = {}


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
    allow_old_code()
    sys.meta_path.insert(0, Finder())
    sys.meta_path.insert(0, PartFinder())
    sys.meta_path.append(OldFinder())
    sys.meta_path.append(BareFinder())
    for name in [n for n in patches if n in sys.modules]:
        patches.pop(name)(sys.modules[name])


class OldFinder(importlib.abc.MetaPathFinder):
    """Asks finders made for Python before 3.12, such as that of old copies of
    `six` that packages bring."""

    def find_spec(self, name, path=None, target=None):
        if name in older:
            return older[name]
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


class BareFinder(importlib.abc.MetaPathFinder):
    """In Sublime Text 2 all plugins were modules without a package, and could
    import each other by the names of their files, such as `exec`."""

    # What was found while a plugin loads, and the real names. The next plugin
    # may mean another file.
    found = {}

    def find_spec(self, name, path=None, target=None):
        file = asking() if path is None else None
        if file is None:
            return None
        end = file.find(remex_host.SUFFIX + os.sep)
        if file.startswith(os.path.join(remex_host.folders, "")):
            inside = os.path.relpath(file, remex_host.folders)
        elif end >= 0:
            root = file[:end]
            inside = os.path.basename(root) + file[end + len(remex_host.SUFFIX) :]
        else:
            return None
        if remex_convert.will_change(file, name) or is_recent(inside.split(os.sep)[0]):
            return None
        parts = [p.replace(".", remex_host.DOT) for p in inside.split(os.sep)[:-1]]
        plugins = sys.modules["sublime_plugin"].modules
        places = [".".join(parts[:n]) for n in range(len(parts), 0, -1)] + ["Default"]
        for real in [p + "." + name for p in places] + [m for m in plugins if m.partition(".")[2] == name]:
            try:
                spec = importlib.util.find_spec(real)
            except (ImportError, ValueError, AttributeError):
                continue
            if spec and spec.origin != file and spec.loader:
                self.found[name] = real
                return importlib.machinery.ModuleSpec(name, SameModule(real), is_package=False)
        return None

    @classmethod
    def forget(cls):
        for name in cls.found:
            for known in [m for m in sys.modules if m == name or m.startswith(name + ".")]:
                del sys.modules[known]
        cls.found.clear()


@functools.lru_cache(None)
def is_recent(package):
    """Those for Sublime Text 4 say which Python they want."""
    file = ".python-version"
    if os.path.exists(os.path.join(remex_host.folders, package, file)):
        return True
    archive = os.path.join(remex_host.archives, package + remex_host.SUFFIX)
    return os.path.isfile(archive) and file in remex_host.ArchiveFinder(archive).files()[1]


class PartFinder(importlib.abc.MetaPathFinder):
    """The parts of what `BareFinder` found are not loaded twice either."""

    def find_spec(self, name, path=None, target=None):
        parent, _, last = name.rpartition(".")
        if parent not in BareFinder.found:
            return None
        real = BareFinder.found[parent] + "." + last
        if not importlib.util.find_spec(real):
            return None
        BareFinder.found[name] = real
        return importlib.machinery.ModuleSpec(name, SameModule(real))


class SameModule(importlib.abc.Loader):
    """Gives a module that has another name already."""

    def __init__(self, name):
        self.name = name

    def create_module(self, spec):
        module = importlib.import_module(self.name)
        self.spec = module.__spec__
        return module

    def exec_module(self, module):
        module.__spec__ = self.spec


def asking():
    """The file of a package that imports something, unless it is prepared for
    not finding it."""
    frame = sys._getframe(2)
    while frame and frame.f_code.co_filename.startswith("<frozen"):
        frame = frame.f_back
    if frame and frame.f_code.co_filename == remex_python2.__file__:
        frame = frame.f_back
    if not frame or not remex_convert.is_plugin(frame.f_code.co_filename):
        return None
    caught = getattr(dis, "_parse_exception_table", lambda code: ())(frame.f_code)
    return None if any(e.start <= frame.f_lasti < e.end for e in caught) else frame.f_code.co_filename


def with_old_ends(data):
    """Until Python 3.7 a `StopIteration` inside of a generator was its end, and
    is an error since then."""
    text = data if isinstance(data, bytes) else data.encode() if isinstance(data, str) else b""
    if not re.search(rb"\byield\b", text) or not re.search(rb"\bnext\b|\bStopIteration\b", text):
        return data
    try:
        tree = ast.parse(data)
    except (SyntaxError, ValueError):
        return data
    ending = ast.parse("def f():\n try: pass\n except StopIteration as _remex_end: return _remex_end.value").body[0].body[0]
    changed = False
    for f in [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef)]:
        inside = list(own_nodes(f))
        ends = any(is_end(n) for n in inside)
        if ends and any(isinstance(n, (ast.Yield, ast.YieldFrom)) for n in inside):
            first = 1 if ast.get_docstring(f, False) is not None else 0
            handler = copy.deepcopy(ending.handlers[0])
            for n in ast.walk(handler):
                if hasattr(n, "lineno"):
                    ast.copy_location(n, f)
            # A function that is only its text is no generator.
            f.body[first:] = [ast.copy_location(ast.Try(f.body[first:], [handler], [], []), f)]
            changed = True
    return tree if changed else data


def own_nodes(function):
    """What is in a function, without that of the functions inside of it."""
    left = list(function.body)
    while left:
        node = left.pop()
        yield node
        if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda, ast.ClassDef)):
            left.extend(ast.iter_child_nodes(node))


def is_end(node):
    if isinstance(node, ast.Raise):
        of = node.exc.func if isinstance(node.exc, ast.Call) else node.exc
        return of is None or getattr(of, "id", None) == "StopIteration"
    if not isinstance(node, ast.Call) or len(node.args) > 1:
        return False
    return getattr(node.func, "id", None) == "next" or getattr(node.func, "attr", None) == "next"


def allow_old_code():
    loader = importlib.machinery.SourceFileLoader
    real = loader.source_to_code

    def compiled(self, data, path, *args, **options):
        if remex_convert.is_plugin(path):
            data = with_old_ends(data)
        return real(self, data, path, *args, **options)

    def source_to_code(self, data, path, *args, **options):
        other = isinstance(data, bytes) and remex_convert.translated(data, path)
        if other:
            return compiled(self, other, path, *args, **options)
        if isinstance(data, bytes) and remex_convert.is_for_python_2(data, path):
            other = remex_convert.translate(data, path, always=True)
            if other:
                return compiled(self, other, path, *args, **options)
        try:
            return compiled(self, data, path, *args, **options)
        except SyntaxError:
            if not isinstance(data, bytes):
                raise
            other = remex_convert.async_as_name(data)
            if other and remex_convert.is_right(other, path):
                return compiled(self, other, path, *args, **options)
            other = remex_convert.translate(data, path)
            if other is None:
                raise
        return compiled(self, other, path, *args, **options)

    # What was compiled in another way before is not used.
    outside = importlib._bootstrap_external
    usual = outside.cache_from_source

    def cache_from_source(path, *args, **options):
        if remex_convert.is_plugin(os.fspath(path)):
            options["optimization"] = "remex" + remex_convert.VERSION
        return usual(path, *args, **options)

    outside.cache_from_source = importlib.util.cache_from_source = cache_from_source
    loader.source_to_code = source_to_code
    loader.exec_module = remex_host.ArchiveLoader.exec_module = remex_python2.run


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
    add(m, DictMixin=abc.MutableMapping)


@patch("time")
def _(m):
    add(m, clock=time.perf_counter)


@patch("sys")
def _(m):
    add(m, setcheckinterval=lambda n: None, getcheckinterval=lambda: 100, setdefaultencoding=lambda name: None)


@patch("itertools")
def _(m):
    add(m, izip=zip, imap=map, ifilter=filter, izip_longest=m.zip_longest, ifilterfalse=m.filterfalse)


@patch("email")
def _(m):
    """Its modules had other names."""
    names = {"Utils": "utils", "Encoders": "encoders", "Header": "header", "Charset": "charset", "Errors": "errors"}
    names.update({n: n.lower() for n in ("Message", "Parser", "Generator", "FeedParser")})
    names["Iterators"] = "iterators"
    names.update({n: "mime." + n[4:].lower() for n in "MIMEText MIMEBase MIMEMultipart MIMEImage MIMEAudio".split()})
    for old, new in names.items():
        spec = importlib.machinery.ModuleSpec("email." + old, SameModule("email." + new))
        older[spec.name] = spec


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
