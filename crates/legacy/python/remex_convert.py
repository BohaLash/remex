"""Translates plugins that were written for Python 2.

This is done by `fissix`, which grew out of the `2to3` of Python itself and is
installed next to Python. The files of packages stay as they are: what was
translated is kept in a folder of its own.
"""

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

# Translations of other versions are made again.
VERSION = "1"

folder = ""
known = set()
forced = set()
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
OLD_NAMES = {"basestring", "file", "long", "raw_input", "reduce", "unichr", "unicode", "xrange"}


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
                return f.read()
        except OSError:
            known.discard(file_of(data))
    return translate(data, path) if path in forced else None


def translate(data, path):
    """The text of a file for this Python, or nothing."""
    if not is_plugin(path):
        return None
    text = decode(data)
    if text is None:
        return None
    # Old Python counted a tab as up to eight spaces.
    texts = [text] if text.expandtabs(8) == text else [text, text.expandtabs(8)]
    found = None if path in forced else next((t for t in texts if is_right(t, path)), None)
    if found is None:
        if not prepare():
            return None
        found = next(filter(None, (convert(t, path) for t in texts)), None)
    if found is None:
        return None
    os.makedirs(kept(), exist_ok=True)
    name = file_of(data)
    with open(os.path.join(kept(), name), "w", encoding="utf-8") as f:
        f.write(found)
    known.add(name)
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
    fix_import.exists = lambda path: path.endswith("__init__.py") or is_there(path)
    prefix = "fissix.fixes."
    fixers = [f for f in refactor.get_fixers_from_package("fissix.fixes") if f[len(prefix) + 4 :] not in UNWANTED]
    # First as if `print` were a function, which many files use for both.
    for options in {"print_function": True}, {}:
        tools.append(refactor.RefactoringTool(fixers, options))
    return True


def is_there(path):
    """Is there such a file, also inside of an archive?"""
    end = path.find(remex_host.SUFFIX + os.sep)
    if end < 0:
        return os.path.exists(path)
    end += len(remex_host.SUFFIX)
    inside = path[end:].replace(os.sep, "/").strip("/")
    try:
        _, files, folders = remex_host.ArchiveFinder(path[:end]).files()
    except (ImportError, OSError):
        return False
    return inside in files or inside in folders


def convert(text, path):
    # Statements with several modules, of which only some are neighbors, are
    # not understood by the converter.
    text = re.sub(
        r"(?m)^([ \t]*)import ([\w.]+(?:[ \t]*,[ \t]*[\w.]+)+)[ \t]*$",
        lambda m: m[1] + "; ".join("import " + n.strip() for n in m[2].split(",")),
        text,
    )
    # The converter does not know where these went.
    text = re.sub(r"(?m)^([ \t]*)from User(?:Dict|List|String) import\b", r"\1from collections import", text)
    text = re.sub(
        r"(?m)^([ \t]*)from collections import DictMixin[ \t]*$",
        r"\1from collections.abc import MutableMapping as DictMixin",
        text,
    )
    text = re.sub(r"\bimport (User(?:Dict|List|String))(?=[ \t]*(?:$|[;#]))", r"import collections as \1", text, flags=re.M)
    for tool in tools:
        try:
            result = str(tool.refactor_string(text.rstrip() + "\n", path))
        except Exception:
            continue
        if is_right(result, path):
            return result
    return None


def is_old(error):
    """If a plugin failed since a file was written for Python 2, that is
    translated the next time. Tells whether it is worth to try again."""
    trace = error.__traceback__
    path = None
    while trace:
        file = trace.tb_frame.f_code.co_filename
        path = path if file.startswith("<frozen") else file
        trace = trace.tb_next
    if not path or path in forced or not is_plugin(path):
        return False
    name = getattr(error, "name", None)
    if isinstance(error, ImportError) and name:
        beside = os.path.join(os.path.dirname(path), name.partition(".")[0])
        found = name in OLD_MODULES or is_there(beside + ".py") or is_there(beside)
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
