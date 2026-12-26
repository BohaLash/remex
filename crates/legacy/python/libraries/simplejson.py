"""What became the `json` of Python, for plugins that count on the original."""

from json import *  # noqa: F403
from json import JSONDecodeError, decoder, encoder, scanner  # noqa: F401

OrderedDict = __import__("collections").OrderedDict
