"""What code for Python 2 finds around it, once `remex_convert` translated it.

Text and bytes were the same there. So translated modules only see text: what
they read as bytes comes as UTF-8, with a mark for each byte that is none, and
where bytes are needed their text is turned back. For this they get their own
builtins, with another `open` and another `import`, which gives them modules
that do the same. Other modules see nothing of this.
"""

import builtins
import functools
import io
import sys
import types

# The last line of what is translated, by which it is known when it is loaded.
MARK = "__remex_python2__ = True\n"


def to_bytes(x):
    if isinstance(x, File):
        return x.real
    if isinstance(x, str):
        return x.encode("utf-8", "surrogateescape")
    return getattr(x, "__wrapped__", x) if callable(x) else x


def to_text(x):
    return bytes(x).decode("utf-8", "surrogateescape") if isinstance(x, (bytes, bytearray, memoryview)) else x


def real(x):
    return x.real if isinstance(x, File) else x


def decode(x, encoding="utf-8", errors="strict"):
    if not isinstance(x, (str, bytes)):
        return x.decode(encoding, errors) if encoding != "utf-8" or errors != "strict" else x.decode()
    x = to_bytes(x)
    if is_binary(encoding):
        return to_text(coded("decode", x, encoding))
    try:
        return x.decode(encoding, errors)
    except UnicodeDecodeError:
        # It was real text already, which had been fine in the old encoding.
        if encoding.lower().replace("_", "-") in ("ascii", "us-ascii"):
            return to_text(x)
        raise


def encode(x, encoding="utf-8", errors="strict"):
    if not isinstance(x, (str, bytes)):
        return x.encode(encoding, errors) if encoding != "utf-8" or errors != "strict" else x.encode()
    if is_binary(encoding):
        return to_text(coded("encode", to_bytes(x), encoding))
    if encoding.lower().replace("_", "-") in ("utf-8", "utf8"):
        return to_text(x)
    return to_text(to_text(x).encode(encoding, errors))


def is_binary(encoding):
    return encoding.lower() in ("base64", "hex", "zlib", "zip", "bz2", "quopri", "uu", "string-escape", "string_escape")


def coded(way, x, encoding):
    import codecs

    if encoding.lower() in ("string-escape", "string_escape"):
        return getattr(codecs, "escape_" + way)(x)[0]
    return getattr(codecs, way)(x, {"zip": "zlib"}.get(encoding.lower(), encoding.lower()))


def divide(a, b):
    return a // b if isinstance(a, int) and isinstance(b, int) else a / b


def compare(a, b):
    return (a > b) - (a < b)


def by(cmp, key):
    if cmp is None:
        return key
    order = functools.cmp_to_key(cmp)
    return (lambda x: order(key(x))) if key else order


def sort(x, cmp=None, key=None, reverse=False, **options):
    if not isinstance(x, list):
        given = {k: v for k, v in (("cmp", cmp), ("key", key), ("reverse", reverse)) if v}
        return x.sort(**given, **options)
    x.sort(key=by(cmp, key), reverse=bool(reverse))


def sorted_(x, cmp=None, key=None, reverse=False):
    return sorted(x, key=by(cmp, key), reverse=bool(reverse))


def next_(x, *default):
    if hasattr(type(x), "__next__") or not hasattr(x, "next"):
        return next(x, *default)
    try:
        return x.next()
    except StopIteration:
        if default:
            return default[0]
        raise


class File:
    """A file that gives and takes text, whatever it was opened for."""

    def __init__(self, f, is_text=False):
        self.real = f
        self.is_text = is_text or isinstance(f, io.TextIOBase)

    def __getattr__(self, name):
        return getattr(self.__dict__["real"], name)

    def read(self, *n):
        return to_text(self.real.read(*n))

    def readline(self, *n):
        return to_text(self.real.readline(*n))

    def readlines(self, *n):
        return [to_text(x) for x in self.real.readlines(*n)]

    xreadlines = readlines

    def write(self, x):
        self.real.write(to_text(x) if self.is_text else to_bytes(x))

    def writelines(self, lines):
        for x in lines:
            self.write(x)

    def __iter__(self):
        return map(to_text, self.real)

    def __next__(self):
        return to_text(next(self.real))

    next = __next__

    def __enter__(self):
        self.real.__enter__()
        return self

    def __exit__(self, *error):
        return self.real.__exit__(*error)


def open_(name, mode="r", buffering=-1, *args, **options):
    name = to_text(name)
    if "b" not in mode:
        if not args:
            options.setdefault("encoding", "utf-8")
            options.setdefault("errors", "surrogateescape")
            options.setdefault("newline", None if "U" in mode else "\n")
        buffering = -1 if buffering == 0 else buffering
    return File(builtins.open(name, mode, buffering, *args, **options))


def takes_bytes(f):
    """The function `f` for modules that know no bytes."""

    @functools.wraps(f)
    def call(*args, **options):
        return to_text(f(*map(to_bytes, args), **{k: to_bytes(v) for k, v in options.items()}))

    return call


def gives_text(f):
    @functools.wraps(f)
    def call(*args, **options):
        return to_text(f(*map(real, args), **{k: real(v) for k, v in options.items()}))

    return call


def gives_file(f):
    @functools.wraps(f)
    def call(*args, **options):
        return File(f(*args, **options))

    return call


class Hash:
    def __init__(self, h):
        self.h = h

    def __getattr__(self, name):
        return getattr(self.__dict__["h"], name)

    def update(self, x):
        self.h.update(to_bytes(x))

    def digest(self):
        return to_text(self.h.digest())

    def copy(self):
        return Hash(self.h.copy())


def hashes(f, first=0):
    @functools.wraps(f)
    def call(*args, **options):
        return Hash(f(*args[:first], *map(to_bytes, args[first:]), **options))

    return call


# Modules that work with bytes, made for those that do not.
makers = {}
made = {}


def module(name):
    def add(f):
        makers[name] = f
        return f

    return add


class Module(types.ModuleType):
    def __init__(self, real):
        super().__init__(real.__name__)
        self.__dict__.update((k, v) for k, v in vars(real).items() if not isinstance(v, types.ModuleType))
        self.__dict__["_real"] = real

    def __getattr__(self, name):
        found = getattr(self.__dict__["_real"], name)
        return other(found) if isinstance(found, types.ModuleType) else found


def other(m):
    """The module that takes the place of another one, if there is any."""
    maker = makers.get(m.__name__)
    if not maker or isinstance(m, Module):
        return m
    if m.__name__ not in made:
        made[m.__name__] = new = Module(m)
        maker(new, m)
    return made[m.__name__]


def import_(name, globals=None, locals=None, fromlist=(), level=0):
    try:
        return other(builtins.__import__(name, globals, locals, fromlist, level))
    except ImportError as e:
        if isinstance(e, ModuleNotFoundError):
            # Some look at how it is said.
            e.msg = "No module named " + str(e.name)
            e.args = (e.msg,)
        # A neighbor of a module that was found by a folder in `sys.path`.
        if level != 1 or "no known parent package" not in str(e):
            raise
    if name:
        return import_(name, globals, locals, fromlist)
    return types.SimpleNamespace(**{n: import_(n, globals, locals) for n in fromlist})


@module("http")
@module("urllib")
@module("xml")
@module("xml.etree")
def _(m, real):
    """Only what is in it is different."""


@module("base64")
def _(m, real):
    for name in vars(real):
        if name[0] in "abdesu" and name.endswith(("encode", "decode", "string", "bytes")):
            if name not in ("encode", "decode"):
                setattr(m, name, takes_bytes(getattr(real, name)))


@module("binascii")
@module("zlib")
def _(m, real):
    for name, f in vars(real).items():
        if isinstance(f, types.BuiltinFunctionType) and not name.endswith("obj"):
            setattr(m, name, takes_bytes(f))
    m.compressobj = lambda *args: Packer(real.compressobj(*args))
    m.decompressobj = lambda *args: Packer(real.decompressobj(*args))


class Packer:
    """What packs or unpacks piece by piece."""

    def __init__(self, real):
        self._real = real

    def __getattr__(self, name):
        found = getattr(self._real, name)
        return takes_bytes(found) if callable(found) else to_text(found)


@module("hashlib")
def _(m, real):
    for name in real.algorithms_guaranteed:
        if hasattr(real, name):
            setattr(m, name, hashes(getattr(real, name)))
    m.new = hashes(real.new, 1)


@module("md5")
@module("sha")
def _(m, real):
    m.new = hashes(real.new)
    setattr(m, real.__name__, m.new)


@module("hmac")
def _(m, real):
    def new(key, msg=None, digestmod="md5"):
        digestmod = getattr(digestmod, "__wrapped__", digestmod)
        return Hash(real.new(to_bytes(key), to_bytes(msg), digestmod))

    m.new = m.HMAC = new


@module("struct")
def _(m, real):
    m.pack = gives_text(real.pack)

    def unpack(f, x):
        data = to_bytes(x)
        if isinstance(x, str) and len(data) != real.calcsize(f):
            # It was written into the code, a letter for each byte.
            data = x.encode("latin-1", "replace")
        return tuple(map(to_text, real.unpack(f, data)))

    m.unpack = unpack


@module("pickle")
def _(m, real):
    m.loads = lambda x, **o: real.loads(to_bytes(x), **{"encoding": "utf-8", "errors": "surrogateescape", **o})
    m.load = lambda f, **o: real.load(globals()["real"](f), **{"encoding": "utf-8", "errors": "surrogateescape", **o})
    # Without a number the text format was meant.
    m.dumps = lambda x, protocol=0: to_text(real.dumps(x, protocol))
    m.dump = lambda x, f, protocol=0: f.write(m.dumps(x, protocol))


@module("plistlib")
def _(m, real):
    for name in ("readPlist", "writePlist", "readPlistFromBytes", "writePlistToBytes"):
        setattr(m, name, gives_text(getattr(real, name)))
    m.readPlistFromString = takes_bytes(real.loads)
    m.writePlistToString = gives_text(real.dumps)


@module("json")
def _(m, real):
    def without_encoding(f):
        @functools.wraps(f)
        def call(*args, encoding=None, **options):
            return f(*args, **options)

        return call

    for name in ("load", "loads", "dump", "dumps"):
        setattr(m, name, without_encoding(getattr(real, name)))


@module("codecs")
def _(m, real):
    for name in vars(real):
        if name.startswith("BOM"):
            setattr(m, name, to_text(getattr(real, name)))
    m.open = lambda name, mode="r", encoding=None, *args: File(real.open(name, mode, encoding, *args), bool(encoding))
    m.encode, m.decode = encode, decode


@module("os")
def _(m, real):
    m.read = gives_text(real.read)
    m.write = lambda fd, x: real.write(fd, to_bytes(x))
    m.fdopen = gives_file(real.fdopen)
    m.getcwdu = real.getcwd


@module("tempfile")
def _(m, real):
    for name in ("NamedTemporaryFile", "TemporaryFile", "SpooledTemporaryFile"):
        setattr(m, name, gives_file(getattr(real, name)))


@module("zipfile")
def _(m, real):
    class ZipFile(real.ZipFile):
        def __init__(self, file, *args, **options):
            super().__init__(bytes_file(file), *args, **options)

        def read(self, *args, **options):
            # Python itself reads from it, too.
            return to_text(super().read(*args, **options))

    m.ZipFile = ZipFile


@module("gzip")
def _(m, real):
    def GzipFile(filename=None, mode=None, compresslevel=9, fileobj=None, **options):
        return File(real.GzipFile(filename, mode, compresslevel, bytes_file(fileobj), **options))

    m.GzipFile = GzipFile
    m.open = gives_file(real.open)


def bytes_file(f):
    if isinstance(f, io.StringIO):
        return io.BytesIO(to_bytes(f.getvalue()))
    return real(f)


@module("subprocess")
def _(m, real):
    class Popen(real.Popen):
        def __init__(self, *args, **options):
            super().__init__(*args, **options)
            for name in ("stdin", "stdout", "stderr"):
                f = getattr(self, name)
                if f is not None:
                    setattr(self, name, File(f))

        def communicate(self, input=None, **options):
            files = self.stdin, self.stdout, self.stderr
            is_text = any(f is not None and f.is_text for f in files)
            self.stdin, self.stdout, self.stderr = (f and f.real for f in files)
            try:
                found = super().communicate(to_text(input) if is_text else to_bytes(input), **options)
            finally:
                self.stdin, self.stdout, self.stderr = files
            return tuple(map(to_text, found))

    m.Popen = Popen
    m.check_output = takes_bytes_as("input", real.check_output)


def takes_bytes_as(name, f):
    @functools.wraps(f)
    def call(*args, **options):
        if name in options:
            options[name] = to_bytes(options[name])
        return to_text(f(*args, **options))

    return call


class Response(File):
    """What a server answered."""

    def __init__(self, r):
        super().__init__(r)
        self.is_text = False

    def getheaders(self, *name):
        return self.real.headers.get_all(*name, []) if name else self.real.getheaders()


@module("urllib.request")
def _(m, real):
    class Request(real.Request):
        def __init__(self, url, data=None, *args, **options):
            super().__init__(url, to_bytes(data), *args, **options)

        def add_data(self, data):
            self.data = to_bytes(data)

        def has_data(self):
            return self.data is not None

        def get_data(self):
            return to_text(self.data)

        def get_host(self):
            return self.host

        def get_type(self):
            return self.type

    def answers(f):
        @functools.wraps(f)
        def call(url, data=None, *args, **options):
            return Response(f(url, to_bytes(data), *args, **options))

        return call

    def build_opener(*handlers):
        opener = real.build_opener(*handlers)
        opener.open = answers(opener.open)
        return opener

    def install_opener(opener):
        # What it opens stays as it is for others.
        vars(opener).pop("open", None)
        real.install_opener(opener)

    m.Request, m.build_opener, m.install_opener = Request, build_opener, install_opener
    m.urlopen = answers(real.urlopen)


@module("http.client")
def _(m, real):
    def with_text(c):
        class Connection(c):
            def __init__(self, *args, key_file=None, cert_file=None, strict=None, **options):
                if cert_file:
                    import ssl

                    options["context"] = options.get("context") or ssl.create_default_context()
                    options["context"].load_cert_chain(cert_file, key_file)
                super().__init__(*args, **options)

            def request(self, method, url, body=None, *args, **options):
                super().request(method, url, to_bytes(body), *args, **options)

            def send(self, data):
                super().send(to_bytes(data))

            def getresponse(self, *_, **__):
                return Response(super().getresponse())

        return Connection

    m.HTTPConnection = with_text(real.HTTPConnection)
    # Without a working `ssl` it is not there.
    if hasattr(real, "HTTPSConnection"):
        m.HTTPSConnection = with_text(real.HTTPSConnection)


@module("socket")
def _(m, real):
    class Socket(real.socket):
        def send(self, x, *args):
            return super().send(to_bytes(x), *args)

        def sendall(self, x, *args):
            return super().sendall(to_bytes(x), *args)

        def sendto(self, x, *args):
            return super().sendto(to_bytes(x), *args)

        def recv(self, *args):
            return to_text(super().recv(*args))

        def recvfrom(self, *args):
            x, address = super().recvfrom(*args)
            return to_text(x), address

        def accept(self):
            fd, address = self._accept()
            return Socket(self.family, self.type, self.proto, fileno=fd), address

        def makefile(self, mode="r", *_, **__):
            return File(super().makefile(mode.replace("b", "") + "b"))

    def create_connection(*args, **options):
        s = real.create_connection(*args, **options)
        return Socket(s.family, s.type, s.proto, fileno=s.detach())

    m.socket = m.SocketType = Socket
    m.create_connection = create_connection


@module("xml.etree.ElementTree")
def _(m, real):
    m.tostring = gives_text(real.tostring)
    m.fromstring = m.XML = takes_bytes(real.fromstring)


@module("builtins")
def _(m, real):
    # What is put there is seen everywhere.
    m.__class__ = Shared


class Shared(Module):
    def __setattr__(self, name, value):
        surroundings()[name] = value


@module("imp")
def _(m, real):
    def find_module(name, path=None):
        try:
            return real.find_module(name, path)
        except ImportError:
            raise ImportError("No module named " + name) from None

    m.find_module = find_module


@module("traceback")
def _(m, real):
    # Some gave the error, which did nothing.
    m.format_exc = lambda limit=None: real.format_exc(limit if isinstance(limit, int) else None)
    m.print_exc = lambda limit=None, file=None: real.print_exc(limit if isinstance(limit, int) else None, file)


@module("string")
def _(m, real):
    m.letters, m.lowercase, m.uppercase = real.ascii_letters, real.ascii_lowercase, real.ascii_uppercase
    m.maketrans = str.maketrans
    m.join = lambda words, sep=" ": sep.join(words)
    m.joinfields = m.join
    m.atoi, m.atof, m.atol = int, float, int
    for name in "split rsplit replace strip lstrip rstrip lower upper find rfind count index zfill ljust rjust".split():
        setattr(m, name, getattr(str, name))
    m.capitalize, m.swapcase, m.translate = str.capitalize, str.swapcase, str.translate
    m.splitfields = m.split


@module("itertools")
def _(m, real):
    m.izip, m.imap, m.ifilter = zip, map, filter
    m.izip_longest, m.ifilterfalse = real.zip_longest, real.filterfalse


def execfile(name, globals=None, locals=None):
    if globals is None:
        frame = sys._getframe(1)
        globals, locals = frame.f_globals, frame.f_locals
    with builtins.open(name, "rb") as f:
        exec(compile(f.read(), name, "exec"), globals, locals or globals)


@functools.lru_cache(None)
def surroundings():
    """The builtins of translated modules."""
    found = dict(vars(builtins))
    found.update(
        __import__=import_,
        __builtin__=other(builtins),
        _remex_decode=decode,
        _remex_encode=encode,
        _remex_divide=divide,
        _remex_sort=sort,
        open=open_,
        file=open_,
        sorted=sorted_,
        next=next_,
        cmp=compare,
        unicode=str,
        basestring=str,
        long=int,
        unichr=chr,
        xrange=range,
        reduce=functools.reduce,
        intern=sys.intern,
        apply=lambda f, args=(), options={}: f(*args, **options),
        execfile=execfile,
    )
    return found


def run(loader, module):
    """Runs the code of a module, for a loader."""
    code = loader.get_code(module.__name__)
    if code is None:
        raise ImportError("no code for " + module.__name__, name=module.__name__)
    run_code(code, module)


def run_code(code, module):
    if "__remex_python2__" in code.co_names:
        module.__dict__["__builtins__"] = surroundings()
    exec(code, module.__dict__)
