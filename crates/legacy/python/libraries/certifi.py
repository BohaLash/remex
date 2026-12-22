"""Where the certificates of the system are, for plugins that ask certifi.

Sublime Text brings that library along. This one is only used if no package
has installed the real one.
"""

import os
import ssl

_PLACES = (
    "/etc/ssl/cert.pem",
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
)


def where():
    known = ssl.get_default_verify_paths()
    for path in (known.cafile, known.openssl_cafile) + _PLACES:
        if path and os.path.isfile(path):
            return path
    raise FileNotFoundError("the system has no file with certificates")


def contents():
    with open(where(), encoding="utf-8", errors="replace") as f:
        return f.read()
