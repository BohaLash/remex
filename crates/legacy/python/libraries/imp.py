"""The module of older versions of Python, as far as plugins use it."""

import importlib
import importlib.machinery
import importlib.util
import os
import sys
import types

SEARCH_ERROR, PY_SOURCE, PY_COMPILED, C_EXTENSION, _, PKG_DIRECTORY = range(6)
new_module = types.ModuleType
cache_from_source = importlib.util.cache_from_source
source_from_cache = importlib.util.source_from_cache


def reload(module):
    """Unlike that of today this leaves `sys.modules` alone, since plugins go
    through it meanwhile."""
    name = module.__spec__.name if module.__spec__ else module.__name__
    spec = importlib.util.find_spec(name) if sys.modules.get(name) is module else None
    if spec is None or not hasattr(spec.loader, "exec_module"):
        return importlib.reload(module)
    module.__spec__, module.__loader__ = spec, spec.loader
    spec.loader.exec_module(module)
    return sys.modules.get(name, module)


def get_suffixes():
    return [(s, "r", PY_SOURCE) for s in importlib.machinery.SOURCE_SUFFIXES]


def get_magic():
    return importlib.util.MAGIC_NUMBER


def acquire_lock():
    pass


release_lock = acquire_lock


def lock_held():
    return False


def load_source(name, path, file=None):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def find_module(name, path=None):
    for folder in sys.path if path is None else path:
        package = os.path.join(folder, name)
        if os.path.isfile(os.path.join(package, "__init__.py")):
            return None, package, ("", "", PKG_DIRECTORY)
        if os.path.isfile(package + ".py"):
            return open(package + ".py", encoding="utf-8"), package + ".py", (".py", "r", PY_SOURCE)
    raise ImportError("No module named %r" % name, name=name)


def load_module(name, file, path, description):
    if description[2] == PKG_DIRECTORY:
        path = os.path.join(path, "__init__.py")
    return load_source(name, path)


def load_package(name, path):
    return load_source(name, os.path.join(path, "__init__.py"))
