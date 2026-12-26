"""Translates plugins that were written for Python 2.

This is done by `fissix`, which grew out of the `2to3` of Python itself and is
installed next to Python. The files of packages stay as they are: what was
translated is kept in a folder of its own.
"""

import ast
import hashlib
import importlib.util
import io
import logging
import os
import re
import sys
import tokenize
import types

import remex_host
import remex_python2

# Translations of other versions are made again, and compiled again.
VERSION = "3"

folder = ""
known = set()
forced = set()
# Those that have files for Python 2.
packages = set()
tools = []

# These change code that works, or only how it looks.
UNWANTED = {"buffer", "idioms", "input", "set_literal", "ws_comma", "callable"}
# Python has these no more, or under other names.
OLD_MODULES = set(
    "__builtin__ BaseHTTPServer CGIHTTPServer ConfigParser Cookie HTMLParser Queue ScrolledText "
    "SimpleHTTPServer SimpleXMLRPCServer SocketServer StringIO Tkinter UserDict UserList UserString "
    "_winreg anydbm cPickle cStringIO commands cookielib copy_reg dummy_thread htmlentitydefs httplib "
    "robotparser thread tkFileDialog tkMessageBox urllib urllib2 urlparse xmlrpclib".split()
)
# Only code for Python 2 has these, unless it also looks where it is.
OLD_CODE = re.compile(
    rb"\b(?:unicode|xrange|basestring|raw_input|unichr|reload|long|cmp|execfile|has_key|iteritems|itervalues|iterkeys"
    rb"|urllib|urllib2|string|izip|imap|ifilter)\b"
)
OLD_PARTS = {
    "itertools": {"izip", "imap", "ifilter", "izip_longest", "ifilterfalse"},
    "string": {"letters", "lowercase", "uppercase", "join"},
    "urllib": {"quote", "unquote", "urlencode", "urlopen", "quote_plus"},
}
AWARE = re.compile(
    rb"\bexcept\b[^:\n]*(?:ImportError|NameError|AttributeError)|\bexcept[ \t]*:\s*(?:\w+[ \t]*=[^=]|import\b|from\b)|version_info|hexversion|\bPY[23]\b"
    rb"|\bsix\b|sublime\.version|\bST[23]\b|__future__ import[^\n]*(?:absolute_import|print_function|unicode_literals)|\bfrom (?:imp|importlib) import reload\b|\bdef (?:unicode|xrange|reload)\b|python_version|major_version"
)
OLD_METHODS = {"has_key", "iteritems", "itervalues", "iterkeys"}
OLD_NAMES = {"__builtin__", "apply", "basestring", "cmp", "coerce", "execfile", "intern", "file", "long", "raw_input", "reduce", "reload", "unichr", "unicode", "xrange"}


def start(path):
    global folder
    folder = path
    if os.path.isdir(kept()):
        known.update(os.listdir(kept()))


def kept():
    return os.path.join(folder, "translated")


def file_of(data):
    return VERSION + "-" + hashlib.sha256(data).hexdigest()[:32] + ".py"


def translated(data, path):
    """What an earlier translation made of a file."""
    if known and file_of(data) in known:
        try:
            with open(os.path.join(kept(), file_of(data)), encoding="utf-8") as f:
                packages.add(package_of(path))
                return f.read()
        except OSError:
            known.discard(file_of(data))
    return translate(data, path) if path in forced else None


def is_for_python_2(data, path):
    """Python can read the file, but the code would fail when it runs. Where one
    file of a folder is so, others are, too: they give each other text."""
    in_old = path.startswith(os.path.join(remex_host.folders, "")) and package_of(path) in packages
    if not in_old and not OLD_CODE.search(data) or AWARE.search(data):
        return False
    try:
        nodes = list(ast.walk(ast.parse(data)))
    except (SyntaxError, ValueError):
        return False
    return not any(map(is_new, nodes)) and (in_old or uses_old(nodes))


def is_new(node):
    """Python 2 could not read this."""
    if isinstance(node, (ast.FunctionDef, ast.Lambda)):
        return bool(node.args.kwonlyargs or getattr(node, "returns", None))
    if isinstance(node, ast.Raise):
        return bool(node.cause)
    if isinstance(node, ast.Call):
        return getattr(node.func, "id", None) == "super" and not node.args
    if isinstance(node, ast.arg):
        return bool(node.annotation)
    return isinstance(node, (ast.JoinedStr, ast.AnnAssign, ast.AsyncFunctionDef, ast.Nonlocal, ast.YieldFrom, ast.NamedExpr))


def uses_old(nodes):
    """Is there something that Python 3 does not have, nor the file itself?"""
    used, own = set(), set()
    for n in nodes:
        if isinstance(n, ast.Name):
            (used if isinstance(n.ctx, ast.Load) else own).add(n.id)
        elif isinstance(n, (ast.FunctionDef, ast.ClassDef)):
            own.add(n.name)
        elif isinstance(n, ast.arg):
            own.add(n.arg)
        elif isinstance(n, (ast.Import, ast.ImportFrom)):
            names = {a.name for a in n.names}
            own.update(a.asname or a.name for a in n.names)
            if isinstance(n, ast.Import) and "urllib2" in names:
                return True
            if isinstance(n, ast.ImportFrom) and not n.level:
                if n.module == "urllib2" or names & OLD_PARTS.get(n.module, set()):
                    return True
    for n in nodes:
        if isinstance(n, ast.Attribute) and n.attr in OLD_PARTS.get(getattr(n.value, "id", None), ()):
            return True
        if isinstance(n, ast.Call) and getattr(n.func, "attr", None) in OLD_METHODS - own:
            return True
    return bool(used & OLD_NAMES - own)


def package_of(path):
    for f in remex_host.folders, remex_host.archives:
        if f and path.startswith(os.path.join(f, "")):
            return os.path.relpath(path, f).split(os.sep)[0]
    return None


def translate(data, path, always=False):
    """The text of a file for this Python, or nothing."""
    if not is_plugin(path):
        return None
    text = decode(data)
    if text is None:
        return None
    # Old Python counted a tab as up to eight spaces.
    texts = [text] if text.expandtabs(8) == text else [text, text.expandtabs(8)]
    found = None if always or path in forced else next((t for t in texts if is_right(t, path)), None)
    if found is None:
        if not prepare():
            return None
        found = next(filter(None, (convert(t, path) for t in texts)), None)
        found = found and found + remex_python2.MARK
    if found is None:
        return None
    os.makedirs(kept(), exist_ok=True)
    name = file_of(data)
    with open(os.path.join(kept(), name), "w", encoding="utf-8") as f:
        f.write(found)
    known.add(name)
    packages.add(package_of(path))
    remex_host.log("translated from an older Python: " + path)
    return found


def is_plugin(path):
    return any(f and path.startswith(os.path.join(f, "")) for f in (remex_host.folders, remex_host.archives))


def decode(data):
    try:
        return importlib.util.decode_source(data)
    except (SyntaxError, UnicodeDecodeError):
        pass
    if b"\0" in data:
        return None
    return io.StringIO(data.decode("latin-1"), None).read()


def is_right(text, path):
    try:
        compile(text, path, "exec", dont_inherit=True)
        return True
    except (SyntaxError, ValueError):
        return False


def prepare():
    """Loads the converter, once."""
    if tools:
        return tools != [None]
    if not os.path.isdir(os.path.join(folder, "fissix")):
        tools.append(None)
        remex_host.log(
            "Some plugins were written for Python 2. Preferences > Legacy Plugins > "
            "Install Support… also installs what translates them."
        )
        return False
    logging.getLogger("RefactoringTool").setLevel(logging.CRITICAL)
    # It only asks this where to keep its tables.
    place = types.ModuleType("platformdirs")
    place.user_cache_dir = lambda *_, **__: os.path.join(folder, "tables")
    before = sys.modules.get("platformdirs")
    sys.modules["platformdirs"] = place
    sys.path.insert(0, folder)
    try:
        from fissix import refactor
        from fissix.fixes import fix_import
    finally:
        sys.path.remove(folder)
        sys.modules.pop("platformdirs")
        if before:
            sys.modules["platformdirs"] = before
    # Packages do not need the file that it wants to see beside others.
    fix_import.FixImport.probably_a_local_import = lambda self, name: (
        not name.startswith(".") and (is_beside(self.filename, name) or is_library(self.filename, name))
    )
    prefix = "fissix.fixes."
    fixers = [f for f in refactor.get_fixers_from_package("fissix.fixes") if f[len(prefix) + 4 :] not in UNWANTED]
    fixers += ["remex_fixes." + f for f in ("fix_calls", "fix_division", "fix_methods")]
    # First as if `print` were a function, which many files use for both.
    for options in {"print_function": True}, {}:
        tools.append(refactor.RefactoringTool(fixers, options))
    return True


def is_there(path):
    """Is there such a file, also inside of an archive?"""
    end = path.find(remex_host.SUFFIX + os.sep)
    if end < 0:
        # The disk of a Mac finds `Types.py` for `types.py`, and Python does not.
        folder, name = os.path.split(path.rstrip(os.sep))
        return os.path.exists(path) and name in os.listdir(folder or ".")
    end += len(remex_host.SUFFIX)
    inside = path[end:].replace(os.sep, "/").strip("/")
    try:
        _, files, folders = remex_host.ArchiveFinder(path[:end]).files()
    except (ImportError, OSError):
        return False
    return inside in files or inside in folders


def simple_import(words, path):
    """The converter does not understand statements with several modules, of
    which only some are neighbors, or with parts of a neighbor."""
    top, _, _ = words[0].partition(".")
    parent, _, last = words[0].rpartition(".")
    if not parent or not is_beside(path, words[0]):
        return "import " + " ".join(words)
    if len(words) > 1:
        return "from %s import %s as %s" % (parent, last, words[2])
    return "import %s; from %s import %s as _%s" % (top, parent, last, last)


def is_beside(path, name):
    """Is there a neighbor of a file that `name` means? Only a folder has parts:
    in `IRC/IRC.py`, `IRC.utils` is of the package."""
    top, _, part = name.partition(".")
    beside = os.path.join(os.path.dirname(path), top)
    return is_there(os.path.join(beside, "__init__.py")) or not part and is_there(beside + ".py")


def is_library(path, name):
    beside = os.path.join(os.path.dirname(path), name)
    return any(is_there(beside + end) for end in (".pyc", ".so"))


def convert(text, path):
    text = re.sub(
        r"(?m)^([ \t]*)import[ \t]+([\w.]+(?:[ \t]+as[ \t]+\w+)?(?:[ \t]*,[ \t]*[\w.]+(?:[ \t]+as[ \t]+\w+)?)*)[ \t]*(?=$|#|;)",
        lambda m: m[1] + "; ".join(simple_import(n.split(), path) for n in m[2].split(",")),
        text,
    )
    # The converter does not know where these went.
    text = re.sub(r"(?m)^([ \t]*)from User(?:Dict|List|String) import\b", r"\1from collections import", text)
    text = re.sub(
        r"(?m)^([ \t]*)from collections import DictMixin[ \t]*$",
        r"\1from collections.abc import MutableMapping as DictMixin",
        text,
    )
    text = re.sub(r"(?m)^([ \t]*except\b.*?\bas[ \t]*)\([ \t]*(\w+)[ \t]*\)([ \t]*:)", r"\1 \2\3", text)
    text = re.sub(r"(?m)(^[ \t]*|;[ \t]*)import (User(?:Dict|List|String))(?=[ \t]*(?:$|[;#]))", r"\1import collections as \2", text)
    for tool in tools:
        try:
            result = str(tool.refactor_string(text.rstrip() + "\n", path))
        except Exception:
            continue
        if is_right(result, path):
            return result
        result = async_as_name(result.encode())
        if result and is_right(result, path):
            return result
    return None


def will_change(path, name):
    """Is a file translated once it cannot import a neighbor?"""
    there = tools != [None] and os.path.isdir(os.path.join(folder, "fissix"))
    return there and path not in forced and is_beside(path, name)


def is_old(error):
    """If a plugin failed since a file was written for Python 2, that is
    translated the next time. Tells whether it is worth to try again."""
    trace = error.__traceback__
    path = None
    while trace:
        file = trace.tb_frame.f_code.co_filename
        path = path if file.startswith("<frozen") or file == remex_python2.__file__ else file
        trace = trace.tb_next
    if not path or path in forced or not is_plugin(path):
        return False
    name = getattr(error, "name", None)
    if isinstance(error, ImportError) and name:
        found = name in OLD_MODULES or is_beside(path, name)
    else:
        found = isinstance(error, NameError) and name in OLD_NAMES
    if not found or not prepare():
        return False
    forced.add(path)
    # What Python made of the file before.
    try:
        os.remove(importlib.util.cache_from_source(path))
    except (OSError, NotImplementedError):
        pass
    return True


def async_as_name(data):
    """Until Python 3.7 `async` and `await` were names like others. Letters that
    only look the same make them names again, and are the same to Python."""
    try:
        text = importlib.util.decode_source(data)
        tokens = [t for t in tokenize.generate_tokens(io.StringIO(text).readline) if t.string.strip()]
    except (SyntaxError, UnicodeDecodeError, tokenize.TokenError):
        return None
    lines = text.splitlines(True)
    after = {"async": ("def", "for", "with"), "await": ()}

    def is_word(t, n):
        return n.string in after[t.string] and n.start[0] == t.end[0]

    pairs = list(zip(tokens, tokens[1:]))
    if any(t.string == "async" and is_word(t, n) and n.string == "def" for t, n in pairs):
        after.pop("await")
    names = [t for t, n in pairs if t.string in after and not is_word(t, n)]
    for t in reversed([t for t in names if t.type == tokenize.NAME]):
        row, column = t.start
        line = lines[row - 1]
        lines[row - 1] = line[:column] + "\uff41" + line[column + 1 :]
    return "".join(lines) if names else None
