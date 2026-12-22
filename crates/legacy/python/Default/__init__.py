"""What plugins import from the package Default, as far as Remex has it."""
import importlib


def __getattr__(name):
    # `import Default` is enough for `Default.exec`: Sublime Text has loaded
    # all of its own plugins before.
    try:
        return importlib.import_module("Default." + name)
    except ModuleNotFoundError:
        raise AttributeError(name) from None
