"""Servers and clients that share a loop. Python had this until 3.12."""

import errno
import select
import socket
import sys
import time
import traceback

socket_map = {}


class ExitNow(Exception):
    pass


_reraised_exceptions = ExitNow, KeyboardInterrupt, SystemExit


def poll(timeout=0.0, map=None):
    map = socket_map if map is None else map
    known = list(map.items())
    r = [fd for fd, o in known if o.readable()]
    w = [fd for fd, o in known if o.writable() and not o.accepting]
    if not r and not w:
        time.sleep(timeout or 0)
        return
    r, w, e = select.select(r, w, set(r + w), timeout)
    for ready, act in (r, "handle_read_event"), (w, "handle_write_event"), (e, "handle_expt_event"):
        for fd in ready:
            if fd in map:
                guarded(map[fd], act)


def guarded(o, act):
    try:
        getattr(o, act)()
    except _reraised_exceptions:
        raise
    except Exception:
        o.handle_error()


poll2 = poll


def loop(timeout=30.0, use_poll=False, map=None, count=None):
    map = socket_map if map is None else map
    while map and count != 0:
        poll(timeout, map)
        count = None if count is None else count - 1


def close_all(map=None, ignore_all=False):
    map = socket_map if map is None else map
    for o in list(map.values()):
        o.close()
    map.clear()


class dispatcher:
    debug = connected = accepting = connecting = closing = False
    addr = None

    def __init__(self, sock=None, map=None):
        self._map = socket_map if map is None else map
        self._fileno = self.socket = None
        if sock:
            sock.setblocking(False)
            self.set_socket(sock)
            try:
                self.addr = sock.getpeername()
                self.connected = True
            except OSError:
                pass

    def add_channel(self, map=None):
        (self._map if map is None else map)[self._fileno] = self

    def del_channel(self, map=None):
        (self._map if map is None else map).pop(self._fileno, None)
        self._fileno = None

    def create_socket(self, family=socket.AF_INET, type=socket.SOCK_STREAM):
        sock = socket.socket(family, type)
        sock.setblocking(False)
        self.set_socket(sock)

    def set_socket(self, sock, map=None):
        self.socket, self._fileno = sock, sock.fileno()
        self.add_channel(map)

    def set_reuse_addr(self):
        self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)

    def readable(self):
        return True

    def writable(self):
        return True

    def listen(self, num):
        self.accepting = True
        return self.socket.listen(num)

    def bind(self, addr):
        self.addr = addr
        return self.socket.bind(addr)

    def connect(self, address):
        self.connected, self.connecting = False, True
        err = self.socket.connect_ex(address)
        if err in (errno.EINPROGRESS, errno.EALREADY, errno.EWOULDBLOCK):
            self.addr = address
        elif err in (0, errno.EISCONN):
            self.addr = address
            self.handle_connect_event()
        else:
            raise OSError(err, errno.errorcode.get(err))

    def accept(self):
        try:
            return self.socket.accept()
        except (BlockingIOError, ConnectionAbortedError):
            return None

    def send(self, data):
        try:
            return self.socket.send(data)
        except BlockingIOError:
            return 0
        except (ConnectionError, OSError):
            self.handle_close()
            return 0

    def recv(self, buffer_size):
        try:
            data = self.socket.recv(buffer_size)
        except ConnectionError:
            data = b""
        if not data:
            self.handle_close()
        return data

    def close(self):
        self.connected = self.accepting = self.connecting = False
        self.del_channel()
        if self.socket is not None:
            self.socket.close()

    def handle_read_event(self):
        if self.accepting:
            self.handle_accept()
            return
        if not self.connected and self.connecting:
            self.handle_connect_event()
        self.handle_read()

    def handle_connect_event(self):
        err = self.socket.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR)
        if err:
            raise OSError(err, errno.errorcode.get(err))
        self.handle_connect()
        self.connected, self.connecting = True, False

    def handle_write_event(self):
        if self.accepting:
            return
        if not self.connected and self.connecting:
            self.handle_connect_event()
        self.handle_write()

    def handle_expt_event(self):
        self.handle_expt()

    def handle_error(self):
        self.log_info(traceback.format_exc(), "error")
        self.handle_close()

    def handle_accept(self):
        pair = self.accept()
        if pair is not None:
            self.handle_accepted(*pair)

    def handle_accepted(self, sock, addr):
        sock.close()

    def handle_close(self):
        self.close()

    def handle_expt(self):
        pass

    handle_read = handle_write = handle_connect = handle_expt

    def log(self, message):
        sys.stderr.write("log: %s\n" % message)

    def log_info(self, message, type="info"):
        print("%s: %s" % (type, message))


class dispatcher_with_send(dispatcher):
    out_buffer = b""

    def initiate_send(self):
        n = dispatcher.send(self, self.out_buffer[:65536])
        self.out_buffer = self.out_buffer[n:]

    handle_write = initiate_send

    def writable(self):
        return not self.connected or bool(self.out_buffer)

    def send(self, data):
        self.out_buffer += data
        self.initiate_send()
