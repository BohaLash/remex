"""The parts of a module of older versions of Python that plugins use."""

import html
from email.message import Message
from urllib.parse import parse_qs, parse_qsl  # noqa: F401


def escape(s, quote=False):
    return html.escape(s, quote)


def parse_header(line):
    m = Message()
    m["content-type"] = line
    (name, _), *params = m.get_params()
    return name, dict(params)
