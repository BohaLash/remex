"""The module of older versions of Python, for the usual formats."""

KINDS = [
    (b"\x89PNG\r\n\x1a\n", 0, "png"), (b"GIF87a", 0, "gif"), (b"GIF89a", 0, "gif"), (b"\xff\xd8\xff", 0, "jpeg"),
    (b"BM", 0, "bmp"), (b"WEBP", 8, "webp"), (b"II*\0", 0, "tiff"), (b"MM\0*", 0, "tiff"),
]


def what(file, h=None):
    if h is None:
        if hasattr(file, "read"):
            at = file.tell()
            h = file.read(32)
            file.seek(at)
        else:
            with open(file, "rb") as f:
                h = f.read(32)
    return next((name for start, at, name in KINDS if h[at:].startswith(start)), None)
