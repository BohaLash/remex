"""The parts of a module of older versions of Python that plugins use."""

import html
from email import message_from_bytes
from email.message import Message
from urllib.parse import parse_qs, parse_qsl  # noqa: F401


def escape(s, quote=False):
    return html.escape(s, quote)


def parse_header(line):
    m = Message()
    m["content-type"] = line
    (name, _), *params = m.get_params()
    return name, dict(params)


class FieldStorage(dict):
    """The fields of a form in the body of a request, as lists of texts. Files
    that are sent are texts as well."""

    def __init__(self, fp=None, headers=None, outerboundary=b"", environ=None, keep_blank_values=False, **_):
        environ = environ or {}
        get = (headers or {}).get
        kind = get("content-type") or environ.get("CONTENT_TYPE", "")
        size = int(get("content-length") or environ.get("CONTENT_LENGTH") or 0)
        body = fp.read(size) if fp and size else b""
        super().__init__()
        if kind.startswith("multipart/"):
            for part in message_from_bytes(b"Content-Type: " + kind.encode() + b"\r\n\r\n" + body).get_payload():
                name = part.get_param("name", header="content-disposition")
                self.setdefault(name, []).append((part.get_payload(decode=True) or b"").decode("utf-8", "replace"))
        else:
            text = body.decode("utf-8", "replace") if isinstance(body, bytes) else body
            self.update(parse_qs(text or environ.get("QUERY_STRING", ""), keep_blank_values))

    def getvalue(self, key, default=None):
        found = self.get(key, [])
        return default if not found else found[0] if len(found) == 1 else found

    def getfirst(self, key, default=None):
        return self.get(key, [default])[0]

    def getlist(self, key):
        return self.get(key, [])
