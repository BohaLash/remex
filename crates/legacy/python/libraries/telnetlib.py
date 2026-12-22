"""A simple client for Telnet. Python had one until 3.13."""

import re
import selectors
import socket
import time

TELNET_PORT = 23
IAC, DONT, DO, WONT, WILL, SB, SE = (bytes([n]) for n in (255, 254, 253, 252, 251, 250, 240))


class Telnet:
    """Refuses all options that the other side wants."""

    def __init__(self, host=None, port=0, timeout=None):
        self.sock, self.eof, self.cooked, self.raw = None, False, b"", b""
        self.option_callback = None
        if host is not None:
            self.open(host, port, timeout)

    def open(self, host, port=0, timeout=None):
        self.host, self.port, self.eof = host, port or TELNET_PORT, False
        options = {} if timeout is None else {"timeout": timeout}
        self.sock = socket.create_connection((host, self.port), **options)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def set_debuglevel(self, level):
        pass

    def set_option_negotiation_callback(self, callback):
        self.option_callback = callback

    def close(self):
        sock, self.sock, self.eof = self.sock, None, True
        if sock:
            sock.close()

    def get_socket(self):
        return self.sock

    def fileno(self):
        return self.sock.fileno()

    def write(self, data):
        self.sock.sendall(data.replace(IAC, IAC + IAC))

    def fill(self, timeout=None):
        """Receives something. Returns whether there was anything in time."""
        if self.eof or self.sock is None:
            return False
        with selectors.DefaultSelector() as s:
            s.register(self.sock, selectors.EVENT_READ)
            if not s.select(timeout):
                return False
        data = self.sock.recv(4096)
        self.eof = not data
        self.raw += data
        self.cook()
        return bool(data)

    def cook(self):
        while True:
            text, mark, rest = self.raw.partition(IAC)
            self.cooked += text.replace(b"\0", b"")
            self.raw = mark + rest
            command = rest[:1]
            if not command:
                return
            if command == IAC:
                self.cooked, self.raw = self.cooked + IAC, rest[1:]
            elif command in (DO, DONT, WILL, WONT):
                if len(rest) < 2:
                    return
                if self.option_callback:
                    self.option_callback(self.sock, command, rest[1:2])
                elif command in (DO, WILL):
                    self.sock.sendall(IAC + (WONT if command == DO else DONT) + rest[1:2])
                self.raw = rest[2:]
            elif command == SB:
                if IAC + SE not in rest:
                    return
                self.raw = rest.partition(IAC + SE)[2]
            else:
                self.raw = rest[1:]

    def take(self, n=None):
        n = len(self.cooked) if n is None else n
        data, self.cooked = self.cooked[:n], self.cooked[n:]
        return data

    def expect(self, patterns, timeout=None):
        patterns = [re.compile(p) if isinstance(p, bytes) else p for p in patterns]
        end = None if timeout is None else time.monotonic() + timeout
        while True:
            for i, p in enumerate(patterns):
                m = p.search(self.cooked)
                if m:
                    return i, m, self.take(m.end())
            left = None if end is None else end - time.monotonic()
            if left is not None and left <= 0 or not self.fill(left):
                if self.eof and not self.cooked:
                    raise EOFError
                return -1, None, self.take()

    def read_until(self, match, timeout=None):
        return self.expect([re.escape(match)], timeout)[2]

    def read_all(self):
        while self.fill():
            pass
        return self.take()

    def read_some(self):
        while not self.cooked and self.fill():
            pass
        return self.take()

    def read_very_eager(self):
        while self.fill(0):
            pass
        return self.read_very_lazy()

    def read_eager(self):
        while not self.cooked and self.fill(0):
            pass
        return self.read_very_lazy()

    def read_very_lazy(self):
        data = self.take()
        if not data and self.eof:
            raise EOFError("telnet connection closed")
        return data

    read_lazy = read_very_lazy
