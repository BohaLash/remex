"""Data as RFC 1014 describes it, which was a module of Python until 3.12."""

import struct


class Error(Exception):
    def __init__(self, msg):
        super().__init__(msg)
        self.msg = msg


class ConversionError(Error):
    pass


class Packer:
    def __init__(self):
        self.reset()

    def reset(self):
        self.parts = []

    def get_buffer(self):
        return b"".join(self.parts)

    get_buf = get_buffer

    def _pack(self, kind, value):
        try:
            self.parts.append(struct.pack(">" + kind, value))
        except struct.error as e:
            raise ConversionError(e.args[0]) from None

    def pack_uint(self, x):
        self._pack("L", x)

    def pack_int(self, x):
        self._pack("l", x)

    pack_enum = pack_int

    def pack_bool(self, x):
        self._pack("L", 1 if x else 0)

    def pack_uhyper(self, x):
        self._pack("Q", x)

    def pack_hyper(self, x):
        self._pack("q", x)

    def pack_float(self, x):
        self._pack("f", x)

    def pack_double(self, x):
        self._pack("d", x)

    def pack_fstring(self, n, s):
        if n < 0:
            raise ValueError("fstring size must be nonnegative")
        self.parts.append(s[:n].ljust((n + 3) // 4 * 4, b"\0"))

    pack_fopaque = pack_fstring

    def pack_string(self, s):
        self.pack_uint(len(s))
        self.pack_fstring(len(s), s)

    pack_opaque = pack_bytes = pack_string

    def pack_list(self, items, pack_item):
        for item in items:
            self.pack_uint(1)
            pack_item(item)
        self.pack_uint(0)

    def pack_farray(self, n, items, pack_item):
        if len(items) != n:
            raise ValueError("wrong array size")
        for item in items:
            pack_item(item)

    def pack_array(self, items, pack_item):
        self.pack_uint(len(items))
        self.pack_farray(len(items), items, pack_item)


class Unpacker:
    def __init__(self, data):
        self.reset(data)

    def reset(self, data):
        self.data, self.at = data, 0

    def get_position(self):
        return self.at

    def set_position(self, position):
        self.at = position

    def get_buffer(self):
        return self.data

    def done(self):
        if self.at < len(self.data):
            raise Error("unextracted data remains")

    def _take(self, n):
        begin, self.at = self.at, self.at + n
        if self.at > len(self.data):
            raise EOFError
        return self.data[begin : self.at]

    def _unpack(self, kind, size):
        return struct.unpack(">" + kind, self._take(size))[0]

    def unpack_uint(self):
        return self._unpack("L", 4)

    def unpack_int(self):
        return self._unpack("l", 4)

    unpack_enum = unpack_int

    def unpack_bool(self):
        return bool(self.unpack_int())

    def unpack_uhyper(self):
        return self._unpack("Q", 8)

    def unpack_hyper(self):
        return self._unpack("q", 8)

    def unpack_float(self):
        return self._unpack("f", 4)

    def unpack_double(self):
        return self._unpack("d", 8)

    def unpack_fstring(self, n):
        if n < 0:
            raise ValueError("fstring size must be nonnegative")
        return self._take((n + 3) // 4 * 4)[:n]

    unpack_fopaque = unpack_fstring

    def unpack_string(self):
        return self.unpack_fstring(self.unpack_uint())

    unpack_opaque = unpack_bytes = unpack_string

    def unpack_list(self, unpack_item):
        items = []
        while more := self.unpack_uint():
            if more != 1:
                raise ConversionError("0 or 1 expected, got %r" % (more,))
            items.append(unpack_item())
        return items

    def unpack_farray(self, n, unpack_item):
        return [unpack_item() for _ in range(n)]

    def unpack_array(self, unpack_item):
        return self.unpack_farray(self.unpack_uint(), unpack_item)
